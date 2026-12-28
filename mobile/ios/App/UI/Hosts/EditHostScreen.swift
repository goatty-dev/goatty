import SwiftUI

/// What was typed as an address has a port that isn't one: `box:99999`.
private func badPort(_ typed: String) -> Bool {
    let text = typed.trimmingCharacters(in: .whitespacesAndNewlines)
    let pattern = #"^(?:.*@)?(?:\[.*]|[^:\[\]]*):([^:]*)$"#
    guard let regex = try? NSRegularExpression(pattern: pattern),
          let match = regex.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)),
          let tail = Range(match.range(at: 1), in: text) else { return false }
    return (UInt16(text[tail]) ?? 0) == 0
}

private func blankEntry(_ text: String) -> Bool { text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

struct EditHostScreen: View {
    let state: AppState
    let id: String?
    @State private var nth = 0

    init(state: AppState, id: String?) {
        self.state = state
        self.id = id
    }

    var body: some View {
        HostForm(state: state, id: id)
            .id(nth)
            // Another code came while the form was open: that's another form.
            .onChange(of: state.drafts) { if id == nil && state.draft != nil { nth += 1 } }
    }
}

/// What most hosts don't need.
private struct More: Equatable {
    /// goattyd keeps the terminals.
    var kept = true
    /// Other addresses, as typed.
    var routes: [String] = []
    var onConnect = ""
    var forwardAgent = false

    init() {}

    init(_ h: Host) {
        kept = h.way != .shell
        routes = h.routes.map { r in
            if r.port == h.port { return r.address }
            return r.address.contains(":") ? "[\(r.address)]:\(r.port)" : "\(r.address):\(r.port)"
        }
        onConnect = h.onConnect ?? ""
        forwardAgent = h.forwardAgent
    }
}

/// Saving ends this many shells, which has to be agreed to: then, whether to connect too.
private struct Ending: Equatable {
    let count: UInt32
    let connect: Bool
}

private struct HostForm: View {
    let state: AppState
    let id: String?
    @Environment(\.window) private var window

    @State private var loaded = false
    @State private var old: Host?
    @State private var name = ""
    @State private var address = ""
    @State private var port = "22"
    @State private var user = ""
    @State private var password = ""
    @State private var forgetPassword = false
    @State private var key: String?
    /// What the login uses has to be plain to see: one of the two, never something chosen in silence.
    @State private var byKey = false
    @State private var jump: String?
    @State private var daemon = ""
    @State private var more = More()
    @State private var expected: [String] = []
    @State private var codeWay: [String] = []
    @State private var advanced = false
    @State private var problem: String?
    @State private var keyError = false
    @State private var deleting = false
    @State private var ending: Ending?
    @FocusState private var toPassword: Bool

    private func load() {
        guard !loaded else { return }
        loaded = true
        let found = state.core.hosts.first { $0.host.id == id }?.host
        // What a scanned code says about a new host.
        let draft = id == nil ? state.draft : nil
        state.draft = nil
        old = found
        key = found?.key
        byKey = found?.key != nil
        jump = found?.jump
        daemon = found?.daemon ?? ""
        guard let from = found ?? draft else { return }
        name = from.name
        address = from.address
        port = String(from.port)
        user = from.user
        more = More(from)
        expected = from.expectedKeys
        codeWay = [from.address, String(from.port)] + More(from).routes
        // Whatever isn't as usual has to be seen, above all what a code brought along.
        advanced = found?.jump != nil || found?.daemon != nil || more != More()
    }

    /// What the code said about the key goes for the addresses it named, no others.
    private var checked: Bool { !expected.isEmpty && [address, port] + more.routes == codeWay }

    /// `ssh -p 2222 me@host` or `me@host:2222`, spread over the fields.
    private func spread() {
        let parsed = parseAddress(text: address)
        if !parsed.address.isEmpty { address = parsed.address }
        if let u = parsed.user { user = u }
        if let p = parsed.port { port = String(p) }
    }

    private func save(connect: Bool, sure: Bool = false) {
        spread()
        guard let number = UInt16(port), number != 0 else {
            problem = "The port is a number from 1 to 65535."
            return
        }
        if byKey && !state.core.keys.contains(where: { $0.id == key }) {
            keyError = true
            return
        }
        if let bad = more.routes.first(where: { badPort($0) }) {
            problem = "The port in \(bad) isn't a number from 1 to 65535."
            return
        }
        let host = made(number)
        if !sure {
            let count = state.core.app.shellsEndedBy(host: host)
            if count > 0 {
                ending = Ending(count: count, connect: connect)
                return
            }
        }
        let secret: String? = password.isEmpty ? (forgetPassword ? "" : nil) : password
        state.run({ [core = state.core] () throws -> String in
            let saved = try core.app.saveHost(host: host, password: secret)
            core.reread(.hosts)
            return saved
        }, done: { saved in
            state.toHosts(connect ? saved : nil)
            if connect {
                state.run { [core = state.core] in core.app.connect(id: saved) }
            }
        }, failed: { problem = $0.words })
    }

    /// The host as the form has it.
    private func made(_ number: UInt16) -> Host {
        let others: [Address] = more.routes.filter { !blankEntry($0) }.map { route in
            let parsed = parseAddress(text: route)
            return Address(address: parsed.address, port: parsed.port ?? number)
        }
        let way: Way = old?.way == .tailscale ? .tailscale : more.kept ? .goattyd : .shell
        let login: String? = byKey ? key : nil
        let path: String? = blankEntry(daemon) ? nil : daemon
        let command: String? = blankEntry(more.onConnect) ? nil : more.onConnect
        let keys: [String] = checked ? expected : []
        return Host(
            id: old?.id ?? "", name: name, address: address, port: number, user: user, key: login, jump: jump, hasPassword: false,
            daemon: path, lastUsed: old?.lastUsed ?? 0, way: way, routes: others, onConnect: command, forwardAgent: more.forwardAgent,
            tailnet: old?.tailnet, expectedKeys: keys
        )
    }

    private struct KeysNow: Equatable {
        let keys: [SshKey]
        let byKey: Bool
        let loaded: Bool
    }

    var body: some View {
        content
            .onAppear { load() }
            // Back from making the first key: it's the one.
            .onChange(of: KeysNow(keys: state.core.keys, byKey: byKey, loaded: loaded), initial: true) {
                let keys = state.core.keys
                if byKey && !keys.contains(where: { $0.id == key }) { key = keys.count == 1 ? keys.first?.id : nil }
            }
            .onChange(of: port) {
                let digits = String(port.filter { $0.isASCII && $0.isNumber }.prefix(5))
                if digits != port { port = digits }
            }
            // Leaving the address field spreads what was typed into it.
            .onReceive(NotificationCenter.default.publisher(for: UITextField.textDidEndEditingNotification)) { note in
                if (note.object as? UITextField)?.text == address { spread() }
            }
            .ask(of: $ending) { e in
                Ask("Save and end open shells?", confirm: "Save", danger: true, onConfirm: {
                    ending = nil
                    save(connect: e.connect, sure: true)
                }, onDismiss: { ending = nil }) {
                    BodyText(endingText(e.count))
                }
            }
            .ask($deleting) {
                Ask(isOneOfMany ? "Remove this connection?" : "Remove \(old?.label ?? "")?", confirm: "Remove", danger: true, onConfirm: { remove() }, onDismiss: { deleting = false }) {
                    BodyText(removalText)
                }
            }
    }

    @ViewBuilder private var content: some View {
        if let host = old, host.way == .tailscale {
            TailscaleHostForm(
                host: host, name: name, error: problem, onName: { name = $0 }, onSave: { save(connect: false) },
                onDelete: { deleting = true }, onBack: { state.back() }
            )
        } else {
            form
        }
    }

    private func endingText(_ count: UInt32) -> String {
        let label = old?.label ?? ""
        let start = count == 1 ? "1 shell is open on \(label). It ends" : "\(count) shells are open on \(label). They end"
        return start + ", because the app has to connect again for this change."
    }

    /// It's only one way to a computer that has more.
    private var isOneOfMany: Bool { old.map { state.core.hosts.ways($0.id).count > 1 } ?? false }

    private var removalText: String {
        if isOneOfMany { return "\(old?.label ?? "") stays, with its other connections." }
        return switch old?.way {
        case .tailscale?: "Its address is deleted from this phone. Sessions on the host keep running. To use it again, pair again."
        case .shell?: "Its address and password are deleted from this phone. Open shells end."
        default: "Its address and password are deleted from this phone. Sessions on the host keep running."
        }
    }

    private func remove() {
        deleting = false
        guard let gone = old?.id else { return }
        state.run({ [core = state.core] in
            try core.app.forgetHost(id: gone)
            core.reread(.hosts)
        }, done: {
            state.back()
            if state.top == .host(gone) { state.back() }
        })
    }

    // ---- the form ----

    private var savedPassword: Bool { old?.hasPassword == true && !forgetPassword }

    private var canSave: Bool { !blankEntry(address) }

    private var form: some View {
        Page(old.map { "Edit \($0.label)" } ?? "Add a host", onBack: { state.back() }) {
            whereTo
            signIn
            advancedRows
        }
        .actions {
            if old != nil { IconAction(.trash, "Remove this host") { deleting = true } }
        }
        .bottom { saveButtons }
    }

    /// Here it's seen from everywhere in the form, whatever it's about.
    @ViewBuilder private var saveButtons: some View {
        if let problem { BodyText(problem, goatty.dangerTone.front) }
        if window.low {
            saveOnly(wide: true)
            saveAndConnect
        } else {
            HStack(spacing: 8) {
                saveOnly(wide: false)
                saveAndConnect
            }
        }
    }

    private func saveOnly(wide: Bool) -> some View {
        QuietButton("Save", .save, wide: wide, enabled: canSave) { save(connect: false) }
    }

    private var saveAndConnect: some View {
        PrimaryButton("Save and connect", .plug, wide: true, enabled: canSave) { save(connect: true) }
    }

    /// A binding that takes back what was said to be wrong once it's changed.
    private func edited(_ value: Binding<String>) -> Binding<String> {
        Binding(get: { value.wrappedValue }, set: { new in
            guard new != value.wrappedValue else { return }
            value.wrappedValue = new
            problem = nil
        })
    }

    @ViewBuilder private var whereTo: some View {
        Field(edited($address), "Address", placeholder: "me@192.168.1.20", kind: .code)
        HStack(alignment: .top, spacing: 8) {
            Field(edited($user), "User", kind: .code)
            Field(edited($port), "Port", kind: .number).frame(width: 104)
        }
        Field($name, "Name (optional)", placeholder: blankEntry(address) ? nil : address, onGo: nameGo)
        if checked && old == nil {
            RowGroup { Item("The code has the host's key", "The app checks by itself that it's the right host.", icon: .shieldCheck) }
        }
    }

    /// From the name on to the password.
    private var nameGo: (() -> Void)? {
        if byKey { return nil }
        return { toPassword = true }
    }

    @ViewBuilder private var signIn: some View {
        SectionTitle("Sign in with")
        Segments([(false, "Password"), (true, "SSH key")], chosen: byKey, icons: [.lock, .keyRound]) {
            byKey = $0
            keyError = false
        }
        if byKey {
            keyChoices
        } else {
            passwordRows
        }
    }

    @ViewBuilder private var keyChoices: some View {
        let keys = state.core.keys
        if keys.isEmpty {
            BodyText("No keys on this phone yet.", keyError ? goatty.dangerTone.front : goatty.muted.c)
        } else {
            RowGroup {
                ForEach(keys) { k in
                    ChoiceItem(k.name, k.home.words(), selected: k.id == key) {
                        key = k.id
                        keyError = false
                    }
                }
            }
            if keyError { BodyText("Choose the key to sign in with.", goatty.dangerTone.front) }
        }
        QuietButton(keys.isEmpty ? "Add a key" : "Manage keys", keys.isEmpty ? .plus : .keyRound) { state.go(.keys) }
        if savedPassword { savedRow("Used if the key is refused.") }
    }

    @ViewBuilder private var passwordRows: some View {
        if savedPassword { savedRow("Encrypted on this phone.") }
        Secret(
            $password, savedPassword ? "New password" : "Password", hint: savedPassword ? nil : "Leave it empty to be asked each time.",
            onGo: { if canSave { save(connect: true) } }
        )
        .focused($toPassword)
    }

    private func savedRow(_ what: String) -> some View {
        RowGroup {
            Item("Saved password", what, icon: .lock)
                .controls { IconAction(.trash, "Forget the saved password") { forgetPassword = true } }
        }
    }

    private var advancedRows: some View {
        RowGroup {
            Item("Advanced", icon: .sliders, onClick: { advanced.toggle() })
                .trailing {
                    Glyph(advanced ? .chevronUp : .chevronDown, advanced ? "Hide" : "Show", size: 18, tint: goatty.faint.c).padding(.trailing, 6)
                }
            if advanced {
                ChoiceRow("Connect through", ways, chosen: jump, icon: .server) {
                    jump = $0
                    problem = nil
                }
                keeping
                if more.kept {
                    inset { daemonField }
                } else {
                    inset { onConnectField }
                }
                inset { otherAddresses }
            }
        }
        .padding(.top, 14)
    }

    /// What `jump` can be.
    private var ways: [Option<String?>] {
        let hosts = state.core.hosts
        var all = [Option<String?>(nil, "Directly", icon: .smartphone)]
        for h in hosts where h.host.id != id && h.host.way != .tailscale {
            all.append(Option<String?>(h.host.id, hosts.nameAbove(h.host, \.route), h.host.route, icon: h.icon()))
        }
        return all
    }

    @ViewBuilder private var keeping: some View {
        SwitchItem("Keep terminals running", more.kept ? "With goattyd on the host" : "They end with the connection", on: more.kept, icon: .squareTerminal) {
            more.kept = $0
            problem = nil
        }
        if !more.kept {
            SwitchItem("Lend SSH keys", "You confirm each use", on: more.forwardAgent, icon: .keyRound) {
                more.forwardAgent = $0
                problem = nil
            }
        }
    }

    /// Fields in a group of rows.
    private func inset(@ViewBuilder _ content: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: 12, content: content).padding(16).frame(maxWidth: .infinity, alignment: .leading).tile()
    }

    private var daemonField: some View {
        Field(edited($daemon), "Path of goattyd", placeholder: "Found by itself", mono: true)
    }

    private var onConnectField: some View {
        Field(edited($more.onConnect), "Run on connect", placeholder: TMUX, hint: "In the first terminal. With tmux, what runs there stays.", mono: true)
    }

    @ViewBuilder private var otherAddresses: some View {
        Text("Other addresses").style(.bodyLarge, goatty.text.c)
        BodyText("For when the host has another one away from home. The app takes the one that answers.", goatty.muted.c)
        ForEach(more.routes.indices, id: \.self) { (i: Int) in
            Field(route(i), "Address \(i + 2)", placeholder: "box.example.com:2222", kind: .code)
                .trailing { IconAction(.x, "Remove this address") { removeRoute(i) } }
        }
        if more.routes.count < 7 {
            QuietButton("Add an address", .plus) {
                more.routes.append("")
                problem = nil
            }
        }
    }

    private func route(_ i: Int) -> Binding<String> {
        Binding(get: { more.routes.indices.contains(i) ? more.routes[i] : "" }, set: { new in
            guard more.routes.indices.contains(i), more.routes[i] != new else { return }
            more.routes[i] = new
            problem = nil
        })
    }

    private func removeRoute(_ i: Int) {
        guard more.routes.indices.contains(i) else { return }
        more.routes.remove(at: i)
        problem = nil
    }
}

/// A paired host has an address of its own and no password: there's little to change.
struct TailscaleHostForm: View {
    let host: Host
    let name: String
    var error: String?
    var onName: (String) -> Void = { _ in }
    var onSave: () -> Void = {}
    var onDelete: () -> Void = {}
    var onBack: () -> Void = {}

    var body: some View {
        Page("Edit \(host.label)", onBack: onBack) {
            Field(Binding(get: { name }, set: { onName($0) }), "Name", placeholder: host.tailnet?.name, error: error)
            RowGroup {
                if host.onTailnet { Item("Address in Tailscale", host.address, icon: .waypoints) }
                if host.onLan { Item("Address in its network", host.tailnet?.lan, icon: .wifi) }
                Item("Paired", "This phone's key opens it. There is no password.", icon: .link)
            }
        }
        .actions { IconAction(.trash, "Remove this host", action: onDelete) }
        .bottom { PrimaryButton("Save", .save, wide: true, action: onSave) }
    }
}
