import SwiftUI

/// The ways a computer gets into the app.
struct AddHostScreen: View {
    let state: AppState
    @State private var around = Around()

    init(state: AppState) { self.state = state }

    var body: some View {
        AddHostPage(
            around: around,
            onNearby: { n in
                if let host = n.host { state.go(.host(host)) } else { state.go(.pairNearby(n)) }
            },
            onBack: { state.back() }, onScan: { state.go(.scan) }, onAddress: { state.go(.editHost(nil)) },
            onDigits: { state.go(.pair()) }, onImport: { state.go(.import) }
        )
        .lookingAround(state.core, into: $around)
    }
}

struct AddHostPage: View {
    let around: Around
    var onNearby: (Nearby) -> Void = { _ in }
    var onBack: () -> Void = {}
    var onScan: () -> Void = {}
    var onAddress: () -> Void = {}
    var onDigits: () -> Void = {}
    var onImport: () -> Void = {}

    var body: some View {
        Page("Add a host", onBack: onBack) {
            SectionTitle("In this network")
            Computers(around: around, onPick: onNearby)
            SectionTitle("Other ways")
            RowGroup {
                way(.scanQrCode, "Scan a code", "Quickest, if goatty is there", onScan)
                way(.keyboard, "Enter an address", "Any computer with SSH", onAddress)
            }
            RowGroup {
                way(.hash, "Compare six digits", "With goatty there, without a camera", onDigits)
                way(.laptop, "Import from a computer", "The hosts in its SSH config", onImport)
            }
            SectionTitle("What the computer needs")
            needs
        }
    }

    private var needs: some View {
        RowGroup {
            Item("SSH", "Comes with Linux and macOS. On a Mac, turn on Remote Login in its settings.", icon: .terminal)
            Item("goatty, if you like", "Keeps terminals running when you leave. The app can install its small part over SSH.", icon: .squareTerminal)
            Item("Tailscale, for away from home", "Connects your devices wherever they are. It has to be on this phone too.", icon: .waypoints)
        }
    }

    private func way(_ icon: Icon, _ title: String, _ detail: String, _ onClick: @escaping () -> Void) -> some View {
        Item(title, detail, onClick: onClick)
            .leading { IconTile(icon) }
            .trailing { Leads() }
    }
}

// ---- codes ----

/// A code to pair with, waiting for a yes.
struct PairCode: Equatable {
    /// Tells it from the same code that's read again.
    let id = UUID()
    let text: String
    let name: String
    let address: String
    /// The host is saved already, and is paired anew.
    let known: Bool
    /// The saved host that has this one's name, but another key: it would take its place.
    let replaces: String?
    /// It's only reached in its own network, not over Tailscale.
    let near: Bool
    /// The code pairs with these too.
    var others: [String] = []
    /// The code has an address for the host's own network too.
    var local = false
    /// It has its yes already: pairing starts by itself, once.
    var now = false
}

extension AppState {
    /// Do what a scanned, pasted or opened code is for. `scanned`: with this app's camera, which is a yes to
    /// pairing. Others can open links, and a clipboard holds what somebody else put there. `unknown`: it isn't one.
    func useCode(_ text: String, scanned: Bool = false, unknown: (@MainActor (String) -> Void)? = nil) {
        run({ [core] in try core.app.readCode(text: text) }, done: { found in
            switch found {
            case .pair(let name, let address, let known, let replaces, let near, let others, let local):
                self.code = PairCode(
                    text: text, name: name, address: address, known: known, replaces: replaces, near: near, others: others, local: local, now: scanned && replaces == nil
                )
            case .ssh(let host, let known):
                if let known {
                    self.say("You have this host already.")
                    self.replace(.host(known))
                } else {
                    self.draft = host
                    self.replace(.editHost(nil))
                }
            }
        }, failed: { e in
            if let unknown { unknown(e.words) } else { self.say(e.words) }
        })
    }
}

private func isOff(_ error: Error?) -> Bool {
    if let e = error as? CoreError, case .TailscaleOff = e { return true }
    return false
}

/// Why the host wasn't reached in its own network either, if Tailscale is off and that was tried too.
private func nearby(_ error: Error?) -> String? {
    if let e = error as? CoreError, case .TailscaleOff(let near) = e { return near }
    return nil
}

/// The host's own network was tried and didn't lead to it.
private func isLost(_ error: Error?) -> Bool {
    if let e = error as? CoreError, case .NotReached = e { return true }
    return nearby(error) != nil
}

/// Over whatever is on screen: whether to pair with the host of a code.
struct PairQuestion: View {
    let state: AppState

    var body: some View {
        if let code = state.code { PairAsk(state: state, code: code).id(code.id) }
    }
}

private struct PairAsk: View {
    let state: AppState
    let code: PairCode
    @State private var busy = false
    @State private var failed: Error?

    init(state: AppState, code: PairCode) {
        self.state = state
        self.code = code
        _busy = State(initialValue: code.now)
    }

    var body: some View {
        PairDialog(found: code, busy: busy, failed: failed, onPair: { pair() }, onTailscale: { openTailscale() }, onDismiss: { state.code = nil })
            .modifier(TailscaleBack(state: state, waiting: isOff(failed), onBack: { pair() }))
            .modifier(AppBack(waiting: isLost(failed), onBack: { pair() }))
            .onAppear {
                if code.now {
                    // Not a second time, should it appear again.
                    state.code?.now = false
                    pair()
                }
            }
    }

    private func pair() {
        busy = true
        failed = nil
        let code = code
        state.run({ [core = state.core] () throws -> Screen in
            defer { core.reread(.hosts) }
            if code.others.isEmpty { return .nextSteps(try core.app.pairWithCode(text: code.text), fresh: true) }
            let all = core.app.pairWithCodes(text: code.text)
            let problems = all.compactMap { p in p.problem.map { "\(p.name): \($0)" } }
            let ids = all.compactMap(\.id)
            if ids.isEmpty { throw CoreError.Failed(why: problems.joined(separator: "\n")) }
            return .paired(ids, problems: problems)
        }, done: { next in
            // It goes on after the question was put away.
            if state.code?.id == code.id {
                state.code = nil
                state.replace(next)
            } else {
                state.say("Paired with \(code.name)")
            }
        }, failed: { e in
            busy = false
            failed = e
            if state.code?.id != code.id { state.say("Couldn't pair with \(code.name)") }
        })
    }
}

struct PairDialog: View {
    let found: PairCode
    var busy = false
    var failed: Error?
    var onPair: () -> Void = {}
    var onTailscale: () -> Void = {}
    var onDismiss: () -> Void = {}

    private var title: String {
        if busy { return "Pairing with \(found.name)" }
        if let replaces = found.replaces { return "Replace \(replaces)?" }
        return found.known ? "Pair with \(found.name) again?" : "Pair with \(found.name)?"
    }

    private var confirm: String {
        if busy { return "Pairing" }
        if failed != nil { return "Try again" }
        return found.replaces != nil ? "Replace" : "Pair"
    }

    var body: some View {
        Ask(
            title, confirm: confirm, danger: found.replaces != nil, dismiss: busy ? "Hide" : "Cancel", enabled: !busy, outside: !busy,
            onConfirm: onPair, onDismiss: onDismiss
        ) {
            BodyText(found.address, goatty.muted.c)
            if !found.others.isEmpty { BodyText("The code also pairs with \(found.others.joined(separator: ", ")).") }
            explanation
        }
    }

    @ViewBuilder private var explanation: some View {
        if isOff(failed) {
            let has = hasTailscale
            BodyText(has ? "Tailscale is off on this phone. Pairing goes on by itself once it's on." : "Tailscale isn't on this phone. Install it and sign in as on the computer.", goatty.warningTone.front)
            if let near = nearby(failed) { BodyText("\(near) In the same Wi-Fi as the computer, pairing works without Tailscale too.") }
            if !found.local { BodyText("On the computer, choose Allow local network next to the code and scan it again, and it works in the same Wi-Fi too.") }
            QuietButton(has ? "Open Tailscale" : "Get Tailscale", .externalLink, action: onTailscale)
        } else if let failed {
            BodyText(failed.words, goatty.dangerTone.front)
        } else if let replaces = found.replaces {
            BodyText("This code has the name of \(replaces), but another key. Go on only if goatty was set up anew there and the code comes from the computer itself.", goatty.warningTone.front)
        } else if found.near {
            BodyText("Then this phone can open terminals on it while both are in the same network, until you unpair it.")
        } else {
            BodyText("Then this phone can open terminals on it over Tailscale, until you unpair it.")
        }
    }
}

// ---- six digits ----

/// What outlives the page for calls that come back late.
private final class Here {
    var gone = false
    var started = false
    var pairing: Pairing?
}

struct PairScreen: View {
    let state: AppState
    private let known: String
    @State private var typed: String
    @State private var pairing: Pairing?
    @State private var busy = false
    @State private var failed: Error?
    /// Tells this page from another one like it that was opened since.
    @State private var here = Here()

    init(state: AppState, address: String = "") {
        self.state = state
        known = address
        _typed = State(initialValue: address)
    }

    var body: some View {
        PairPage(
            address: typed, shown: pairing.map { ($0.name(), $0.code()) }, busy: busy, failed: failed,
            onAddress: {
                if $0 != typed {
                    typed = $0
                    failed = nil
                }
            },
            onStart: { start() }, onSame: { same() }, onOther: { other() },
            onTailscale: { openTailscale() }, onBack: { state.back() }
        )
        .modifier(TailscaleBack(state: state, waiting: isOff(failed), onBack: { start() }))
        .modifier(AppBack(waiting: isLost(failed), onBack: { start() }))
        // Nothing is left to enter.
        .task {
            if !known.isEmpty && !here.started {
                here.started = true
                start()
            }
        }
        .onAppear { here.gone = false }
        // The host's page would show its question for nothing.
        .onDisappear {
            here.gone = true
            here.pairing?.cancel()
        }
    }

    private func show(_ new: Pairing?) {
        here.pairing?.cancel()
        here.pairing = new
        pairing = new
    }

    private func fail(_ why: Error) {
        busy = false
        show(nil)
        failed = why
    }

    private func start() {
        busy = true
        failed = nil
        state.run({ [core = state.core, address = typed] in try core.app.startPairing(address: address) }, done: { p in
            busy = false
            // Too late for a page that was left.
            if here.gone { p.cancel() } else { show(p) }
        }, failed: { fail($0) })
    }

    private func same() {
        busy = true
        guard let p = pairing else { return }
        state.run({ [core = state.core] () throws -> String in
            let id = try p.wait()
            core.reread(.hosts)
            return id
        }, done: { id in
            if !here.gone { state.replace(.nextSteps(id, fresh: true)) }
        }, failed: { e in
            if pairing === p { fail(e) }
        })
    }

    private func other() {
        show(nil)
        state.say(busy ? "Not paired" : "Not paired. Don't confirm it on the host: someone may be in between.")
        busy = false
    }
}

struct PairPage: View {
    let address: String
    /// The host's name and the digits, once it answered.
    let shown: (String, String)?
    var busy = false
    var failed: Error?
    var onAddress: (String) -> Void = { _ in }
    var onStart: () -> Void = {}
    var onSame: () -> Void = {}
    var onOther: () -> Void = {}
    var onTailscale: () -> Void = {}
    var onBack: () -> Void = {}

    private var blank: Bool { address.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    private var go: (() -> Void)? {
        if blank || busy { return nil }
        return onStart
    }

    private var problem: String? {
        guard let failed, !isOff(failed) else { return nil }
        return failed.words
    }

    var body: some View {
        Page("Compare six digits", onBack: onBack) { content }
            .bottom { buttons }
    }

    @ViewBuilder private var content: some View {
        if let shown {
            Digits(question: "Does \(shown.0) show the same digits?", code: shown.1, below: busy ? "Now confirm on the computer too." : "If they differ, someone is in between. Then don't pair.")
        } else {
            if isOff(failed) { TailscaleOff(onOpen: onTailscale) }
            BodyText("On the computer, open goatty's settings, go to Network and choose Show pairing code. Or run this there:", goatty.muted.c)
            CodeBlock("goattyd net pair")
            Field(
                Binding(get: { address }, set: { onAddress($0) }), "Name in Tailscale or address", placeholder: "box.tail1234.ts.net",
                error: problem, kind: .url, onGo: go
            )
        }
    }

    @ViewBuilder private var buttons: some View {
        // Next is what the notice says, and then it goes on by itself.
        if shown == nil && isOff(failed) {
            QuietButton("Try again", .refresh, wide: true, enabled: !blank, action: onStart)
        } else if shown == nil {
            PrimaryButton("Continue", .arrowRight, wide: true, enabled: !blank, busy: busy, action: onStart)
        } else {
            HStack(spacing: 8) {
                QuietButton(busy ? "Cancel" : "Different", .x, wide: true, action: onOther)
                PrimaryButton(busy ? "Waiting for the host" : "The same", .check, wide: true, busy: busy, action: onSame)
            }
        }
    }
}

/// Six digits to compare with those on another screen.
struct Digits: View {
    let question: String
    let code: String
    let below: String
    var icon: Icon = .monitor

    private var spelled: String { code.map { String($0) }.joined(separator: " ") }

    var body: some View {
        VStack(spacing: 16) {
            IconTile(icon, tint: goatty.accentText.c, size: 60, back: goatty.accentSoft.c)
            Text(question).style(.titleLarge, goatty.text.c).multilineTextAlignment(.center)
            Text(verbatim: code).font(.custom("JetBrainsMonoNF-Regular", size: 44, relativeTo: .largeTitle)).kerning(2)
                .foregroundStyle(goatty.text.c).lineLimit(1).minimumScaleFactor(0.5).accessibilityLabel(spelled)
            BodyText(below, goatty.muted.c, align: .center)
        }
        .frame(maxWidth: .infinity).padding(.vertical, 28)
    }
}

/// Tries again when one comes back to the app, while `waiting` for a way to the host. The first try in a network makes
/// iOS ask whether the app may use it, and fails before one could answer. It's as useful after a look at the settings.
private struct AppBack: ViewModifier {
    let waiting: Bool
    let onBack: () -> Void

    func body(content: Content) -> some View {
        content.onReceive(NotificationCenter.default.publisher(for: UIApplication.didBecomeActiveNotification)) { _ in
            if waiting { onBack() }
        }
    }
}

/// Goes on once Tailscale is on again, while `waiting` for it.
private struct TailscaleBack: ViewModifier {
    let state: AppState
    let waiting: Bool
    let onBack: () -> Void

    func body(content: Content) -> some View {
        content.task(id: waiting) {
            guard waiting else { return }
            var off = false
            let core = state.core
            while !Task.isCancelled {
                if UIApplication.shared.applicationState != .background {
                    // An address that is the same in every tailnet.
                    let way = await offMain { core.tailnetWay(address: "100.100.100.100") }
                    if Task.isCancelled { return }
                    if way == .off {
                        off = true
                    } else if off {
                        onBack()
                        return
                    }
                }
                try? await Task.sleep(for: .seconds(1))
            }
        }
    }
}

/// What to do about it is in another app. `near`: it would do to be in the host's network.
struct TailscaleOff: View {
    var near = false
    let onOpen: () -> Void

    var body: some View {
        let has = hasTailscale
        NoticeCard(goatty.warningTone, "Turn on Tailscale", off(has), icon: .waypoints) {
            PrimaryButton(has ? "Open Tailscale" : "Get Tailscale", .externalLink, action: onOpen)
        }
    }

    private func off(_ has: Bool) -> String {
        if !has { return "It isn't on this phone. Install it and sign in as on the computer." }
        if near { return "The host isn't in this network, and Tailscale is off on this phone. The app connects by itself once it's on." }
        return "It's off on this phone. The app connects by itself once it's on."
    }
}
