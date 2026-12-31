import SwiftUI

extension View {
    /// Keeps `around` up to date with the computers around, while this is on screen.
    func lookingAround(_ core: Core, into around: Binding<Around>) -> some View { modifier(LookingAround(core: core, around: around)) }
}

private struct LookingAround: ViewModifier {
    let core: Core
    @Binding var around: Around
    @Environment(\.onTop) private var onTop
    @Environment(\.scenePhase) private var phase

    init(core: Core, around: Binding<Around>) {
        self.core = core
        _around = around
    }

    func body(content: Content) -> some View {
        // Not `.active`: the phone's own question about the network makes the app inactive.
        let on = onTop && phase != .background
        content.task(id: on) {
            guard on else { return }
            for await now in core.around() { around = now }
        }
    }
}

extension Nearby {
    fileprivate var sign: Icon {
        switch os {
        case "macos": .command
        case "linux": .linux
        default: .monitor
        }
    }

    fileprivate var shownName: String { name.trimmingCharacters(in: .whitespaces).isEmpty ? address : name }
}

struct Computers: View {
    let around: Around
    let onPick: (Nearby) -> Void

    var body: some View {
        RowGroup {
            ForEach(around.found, id: \.self) { n in row(n) }
            if around.found.isEmpty { nothing }
        }
    }

    private func row(_ n: Nearby) -> some View {
        let state = n.host != nil ? "You have it already" : n.pairing ? "Ready to pair" : n.address
        let tint = n.pairing && n.host == nil ? goatty.accentText.c : goatty.text.c
        return Item(n.shownName, state, onClick: { onPick(n) })
            .leading { IconTile(n.sign, tint: tint) }
            .trailing { Leads() }
    }

    @ViewBuilder private var nothing: some View {
        if around.refused {
            Item("No access to your network", "Turn on Local Network for goatty in the phone's settings.", onClick: { openPhoneSettings() })
                .leading { IconTile(.wifi, tint: goatty.muted.c) }
                .trailing { Leads() }
        } else if !around.network {
            Item("No Wi-Fi", "Join the network of a computer with goatty to find it here.")
                .leading { IconTile(.wifi, tint: goatty.muted.c) }
        } else if !around.sure {
            Item("Looking for computers", "Those with goatty show up here.")
                .leading { IconTile(.wifi, tint: goatty.muted.c) }
                .trailing { Spinner() }
        } else {
            Item("No computer found yet", "On the computer, open goatty's settings, go to Network and turn on Discoverable on local network.", detailLines: 4)
                .leading { IconTile(.wifi, tint: goatty.muted.c) }
                .trailing { Spinner() }
        }
    }
}

struct PairNearbyScreen: View {
    let state: AppState
    let computer: Nearby
    @State private var around = Around()
    @State private var code = ""
    @State private var busy = false
    @State private var failed: String?

    init(state: AppState, computer: Nearby) {
        self.state = state
        self.computer = computer
    }

    /// It may have another address by now.
    private var now: Nearby {
        if let found = around.found.first(where: { $0.key == computer.key }) { return found }
        var kept = computer
        kept.pairing = computer.pairing && !around.sure
        return kept
    }

    var body: some View {
        PairNearbyPage(
            computer: now, code: code, busy: busy, failed: failed,
            onCode: {
                if $0 != code {
                    code = $0
                    failed = nil
                }
            },
            onPair: { pair() },
            onDigits: { state.go(.pair("\(now.address):\(now.port)")) },
            onBack: { state.back() }
        )
        .lookingAround(state.core, into: $around)
    }

    private func pair() {
        busy = true
        failed = nil
        let target = now
        let key = computer.key
        state.run({ [core = state.core, code = code] () throws -> String in
            let id = try core.app.pairNearby(address: target.address, port: target.port, key: target.key, code: code)
            core.reread(.hosts)
            return id
        }, done: { id in
            // It goes on after the page was left.
            if case .pairNearby(let there) = state.top, there.key == key {
                state.replace(.nextSteps(id, fresh: true))
            } else {
                state.say("Paired with \(target.shownName)")
            }
        }, failed: { e in
            busy = false
            failed = e.words
        })
    }
}

/// A code has 8 letters and digits. The core knows which ones look alike.
func isWholeCode(_ typed: String) -> Bool { typed.filter { $0.isLetter || $0.isNumber }.count == 8 }

struct PairNearbyPage: View {
    let computer: Nearby
    let code: String
    var busy = false
    var failed: String?
    var onCode: (String) -> Void = { _ in }
    var onPair: () -> Void = {}
    var onDigits: () -> Void = {}
    var onBack: () -> Void = {}

    var body: some View {
        Page("Pair with \(computer.shownName)", onBack: onBack) { content }
            .bottom { PrimaryButton("Pair", .link, wide: true, enabled: isWholeCode(code), busy: busy, action: onPair) }
    }

    @ViewBuilder private var content: some View {
        if computer.pairing {
            BodyText("Enter the short code that \(computer.shownName) shows.", goatty.muted.c)
        } else {
            BodyText("On \(computer.shownName), open goatty's settings, go to Network and choose Show pairing code. Or run this there:", goatty.muted.c)
            CodeBlock("goattyd net pair --lan")
        }
        // Not as a password: the phone would offer to keep it.
        Field(
            Binding(get: { code }, set: { onCode(String($0.prefix(16))) }), "Code", placeholder: "H7K9-M2PR",
            error: failed, kind: .capitals, mono: true, onGo: { if isWholeCode(code) && !busy { onPair() } }
        )
        // The field may still show what was cut off.
        .onChange(of: code) { if code.count > 16 { onCode(String(code.prefix(16))) } }
        QuietButton("Compare six digits instead", .hash, wide: true, enabled: !busy, action: onDigits)
            .padding(.top, 8)
    }
}
