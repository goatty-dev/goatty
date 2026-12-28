import CoreImage.CIFilterBuiltins
import SwiftUI

extension SshKey {
    func icon() -> Icon { home == .hardware ? .shieldCheck : .keyRound }
}

extension KeyHome {
    func words() -> String {
        switch self {
        case .hardware: "In secure hardware"
        case .vault: "Encrypted on this phone"
        }
    }
}

private func hasNoWords(_ text: String) -> Bool { text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

struct KeysScreen: View {
    let state: AppState
    @State private var creating = false
    @State private var importing = false

    init(state: AppState) { self.state = state }

    var body: some View {
        KeysPage(
            keys: state.core.keys, onBack: { state.back() }, onKey: { state.go(.key($0.id)) },
            onCreate: { creating = true }, onImport: { importing = true }, onHostKeys: { state.go(.knownHosts) }
        )
        .ask($creating) { CreateKey(state: state, close: { creating = false }) }
        .ask($importing) { ImportKey(state: state, close: { importing = false }) }
    }
}

struct KeysPage: View {
    let keys: [SshKey]
    var onBack: () -> Void = {}
    var onKey: (SshKey) -> Void = { _ in }
    var onCreate: () -> Void = {}
    var onImport: () -> Void = {}
    var onHostKeys: () -> Void = {}

    var body: some View {
        Page("SSH keys", onBack: onBack) {
            if keys.isEmpty {
                EmptyNote(.keyRound, "No keys yet", "Sign in to a host with its password once. Its page then offers to set up a key.")
            } else {
                RowGroup {
                    ForEach(keys) { k in row(k) }
                }
            }
            RowGroup {
                Item("Host keys", "Which hosts you confirmed", icon: .server, onClick: onHostKeys)
                    .trailing { Leads() }
            }
        }
        .bottom {
            HStack(spacing: 8) {
                QuietButton("Import", .download, wide: true, action: onImport)
                PrimaryButton("New key", .plus, wide: true, action: onCreate)
            }
        }
    }

    private func row(_ k: SshKey) -> some View {
        let detail = k.certificate == nil ? k.home.words() : "\(k.home.words()), with a certificate"
        return Item(k.name, detail, onClick: { onKey(k) })
            .leading { IconTile(k.icon()) }
            .trailing { Leads() }
    }
}

private struct CreateKey: View {
    let state: AppState
    let close: () -> Void
    @State private var name: String
    @State private var home = KeyHome.hardware
    @State private var busy = false

    init(state: AppState, close: @escaping () -> Void) {
        self.state = state
        self.close = close
        _name = State(initialValue: UIDevice.current.name)
    }

    var body: some View {
        Ask("New SSH key", confirm: busy ? "Creating" : "Create", enabled: !busy && !hasNoWords(name), onConfirm: { create() }, onDismiss: close) {
            Field($name, "Name", hint: "Hosts see this name too.")
            RowGroup {
                ChoiceItem("Secure hardware", "Safest. The key can't leave this phone.", selected: home == .hardware) { home = .hardware }
                ChoiceItem("Encrypted storage", "For hosts that only take Ed25519.", selected: home == .vault) { home = .vault }
            }
        }
    }

    private func create() {
        busy = true
        state.run({ [core = state.core, name = name, home = home] () throws -> SshKey in
            let key = try core.app.createKey(name: name, home: home)
            core.reread(.keys)
            return key
        }, done: { key in
            close()
            state.go(.key(key.id))
        }, failed: { e in
            busy = false
            state.say(e.words)
        })
    }
}

/// Whether there's a private key in `text`, also in PuTTY's format, which ends with this line.
func holdsPrivateKey(_ text: String) -> Bool { text.contains("PRIVATE KEY-----") || text.contains("Private-MAC:") }

/// The private key that was chosen.
struct PickedKey: View {
    let from: String
    var onRemove: () -> Void = {}

    var body: some View {
        RowGroup {
            Item("Private key", from, icon: .keyRound)
                .controls { IconAction(.x, "Choose another one", action: onRemove) }
        }
    }
}

private struct ImportKey: View {
    let state: AppState
    let close: () -> Void
    @State private var name = ""
    // Neither of these is kept anywhere but in memory.
    @State private var text = ""
    @State private var passphrase = ""
    @State private var from = ""
    @State private var needs = false
    @State private var error: String?
    @State private var picking = false

    init(state: AppState, close: @escaping () -> Void) {
        self.state = state
        self.close = close
    }

    var body: some View {
        Ask("Import a key", confirm: "Import", enabled: !hasNoWords(text), outside: false, onConfirm: { save() }, onDismiss: close) {
            Field($name, "Name")
            key
            if needs {
                Secret($passphrase, "Passphrase", hint: "This key is protected with one.", error: error)
            }
        }
        .fileImporter(isPresented: $picking, allowedContentTypes: [.data, .text, .item]) { result in
            if case .success(let url) = result { open(url) }
        }
    }

    @ViewBuilder private var key: some View {
        if holdsPrivateKey(text) {
            // Nobody needs to see it, least of all over the user's shoulder.
            PickedKey(from: from, onRemove: { take("", "") })
            if !needs, let error { BodyText(error, goatty.dangerTone.front) }
        } else {
            Field(
                Binding(get: { text }, set: { typed($0) }), "Private key", placeholder: "-----BEGIN OPENSSH PRIVATE KEY-----",
                error: error, lines: 4, mono: true
            )
            HStack(spacing: 8) {
                QuietButton("Paste", .clipboardPaste) { take(pasted(secret: true), "Pasted") }
                QuietButton("Open file", .folderOpen) { picking = true }
            }
        }
    }

    private func typed(_ new: String) {
        guard new != text else { return }
        take(new, holdsPrivateKey(new) ? "Pasted" : "")
    }

    private func take(_ what: String, _ place: String) {
        text = what
        from = place
        needs = false
        error = nil
        passphrase = ""
    }

    private func open(_ url: URL) {
        state.run({ () throws -> (String, String) in (try readText(url, most: 64 * 1024), url.lastPathComponent) }, done: { (file: (String, String)) in
            let (content, called) = file
            take(content, "From \(called)")
            if hasNoWords(name) {
                var short = called
                for ending in [".pem", ".key", ".ppk"] where short.hasSuffix(ending) { short.removeLast(ending.count) }
                name = short
            }
        })
    }

    private func save() {
        let label = hasNoWords(name) ? "Imported key" : name
        let secret: String? = passphrase.isEmpty ? nil : passphrase
        state.run({ [core = state.core, text = text] () throws -> SshKey in
            let key = try core.app.importKey(name: label, text: text, passphrase: secret)
            core.reread(.keys)
            return key
        }, done: { key in
            close()
            state.say("\(key.name) is saved")
        }, failed: { e in
            var wants = false
            if let k = e as? KeyError, case .NeedsPassphrase = k { wants = true }
            // Asking for it the first time isn't an error.
            error = wants && !needs ? nil : e.words
            if wants { needs = true }
        })
    }
}

/// What's asked about a key.
private enum KeyAsk {
    case rename
    case certificate
    case noCertificate
    case delete
}

struct KeyScreen: View {
    let state: AppState
    let id: String
    @State private var asked: KeyAsk?

    init(state: AppState, id: String) {
        self.state = state
        self.id = id
    }

    var body: some View {
        if let key = state.core.keys.first(where: { $0.id == id }) {
            page(key)
        } else {
            Color.clear.onAppear { if state.top == .key(id) { state.back() } }
        }
    }

    private func page(_ key: SshKey) -> some View {
        let hosts = state.core.hosts
        let users = hosts.computers().filter { h in hosts.ways(h.host.id).contains { $0.host.key == id } }.map { hosts.nameOf($0.host) }
        return KeyPage(
            key: key, users: users, onBack: { state.back() },
            onCopy: {
                copy(key.publicKey)
                state.say("Copied the public key")
            },
            onShare: { share(key.publicKey) }, onRename: { asked = .rename }, onDelete: { asked = .delete },
            onCertificate: { add in asked = add ? .certificate : .noCertificate }
        )
        .ask(of: $asked) { which in dialog(which, key, users) }
    }

    @ViewBuilder private func dialog(_ which: KeyAsk, _ key: SshKey, _ users: [String]) -> some View {
        switch which {
        case .rename:
            RenameKey(name: key.name, onDismiss: { asked = nil }, onName: { rename($0) })
        case .certificate:
            AddCertificate(state: state, key: key, close: { asked = nil })
        case .noCertificate:
            Ask("Remove the certificate?", confirm: "Remove", danger: true, onConfirm: { removeCertificate() }, onDismiss: { asked = nil }) {
                BodyText("The key stays. Hosts that only trust the certificate refuse it from then on.")
            }
        case .delete:
            Ask("Delete \(key.name)?", confirm: "Delete", danger: true, onConfirm: { delete() }, onDismiss: { asked = nil }) {
                BodyText(users.isEmpty ? "This can't be undone." : "\(users.joined(separator: ", ")) will ask for a password again. This can't be undone.")
            }
        }
    }

    private func rename(_ name: String) {
        asked = nil
        state.run { [core = state.core, id = id] in
            core.app.renameKey(id: id, name: name)
            core.reread(.keys)
        }
    }

    private func removeCertificate() {
        asked = nil
        state.run { [core = state.core, id = id] in
            try core.app.removeCertificate(key: id)
            core.reread(.keys)
        }
    }

    private func delete() {
        asked = nil
        state.run { [core = state.core, id = id] in
            core.app.deleteKey(id: id)
            core.reread(.keys)
            core.reread(.hosts)
        }
    }
}

private struct RenameKey: View {
    let onDismiss: () -> Void
    let onName: (String) -> Void
    @State private var name: String

    init(name: String, onDismiss: @escaping () -> Void, onName: @escaping (String) -> Void) {
        self.onDismiss = onDismiss
        self.onName = onName
        _name = State(initialValue: name)
    }

    var body: some View {
        Ask("Rename the key", confirm: "Rename", enabled: !hasNoWords(name), onConfirm: { onName(name) }, onDismiss: onDismiss) {
            Field($name, "Name")
        }
    }
}

struct KeyPage: View {
    let key: SshKey
    let users: [String]
    var onBack: () -> Void = {}
    var onCopy: () -> Void = {}
    var onShare: () -> Void = {}
    var onRename: () -> Void = {}
    var onDelete: () -> Void = {}
    /// Add one, or take it away.
    var onCertificate: (_ add: Bool) -> Void = { _ in }

    var body: some View {
        Page(key.name, onBack: onBack) {
            about
            SectionTitle("Public key")
            BodyText("Not secret. Belongs in ~/.ssh/authorized_keys on the host.", goatty.muted.c)
            CodeBlock(key.publicKey)
            HStack(spacing: 8) {
                PrimaryButton("Copy", .copy, wide: true, action: onCopy)
                QuietButton("Share", .upload, wide: true, action: onShare)
            }
            SectionTitle("QR code")
            Qr(text: key.publicKey)
            SectionTitle("Fingerprint")
            CodeBlock(key.fingerprint)
            CertificatePart(c: key.certificate, onChange: onCertificate)
        }
        .actions {
            IconAction(.pencil, "Rename", action: onRename)
            IconAction(.trash, "Delete", action: onDelete)
        }
    }

    private var about: some View {
        let used = users.isEmpty ? "No host yet" : users.joined(separator: ", ")
        return RowGroup {
            Item(key.home.words(), key.home == .hardware ? "Can't be copied off this phone" : nil, icon: key.icon())
            Item("Used for", used, icon: .server)
        }
    }
}

/// What a certificate says, or what one is for.
private struct CertificatePart: View {
    let c: KeyCertificate?
    let onChange: (_ add: Bool) -> Void

    var body: some View {
        SectionTitle("Certificate")
        if let c {
            RowGroup {
                first(c)
                Item("Signs in as", c.users.isEmpty ? "Any user" : c.users.joined(separator: ", "), icon: .userRound)
                Item("Signed by", c.signedBy, icon: .shieldCheck)
            }
            QuietButton("Replace it", .refresh) { onChange(true) }
        } else {
            BodyText("Some companies sign keys instead of adding them to every host.", goatty.muted.c)
            QuietButton("Add a certificate", .badgeCheck) { onChange(true) }
        }
    }

    private func standing(_ c: KeyCertificate) -> (String, Tone) {
        let now = UInt64(max(0, Date().timeIntervalSince1970))
        if let until = c.until, until < now { return ("Expired", goatty.dangerTone) }
        if let from = c.from, from > now { return ("Not valid yet", goatty.warningTone) }
        if let until = c.until, until < now + 24 * 3600 { return ("Ends in a day", goatty.warningTone) }
        if let until = c.until, until < now + 7 * 24 * 3600 { return ("Ends soon", goatty.warningTone) }
        return ("Valid", goatty.successTone)
    }

    private func end(_ c: KeyCertificate) -> String {
        guard let until = c.until else { return "Without an end" }
        let date = Date(timeIntervalSince1970: TimeInterval(until))
        return "Until " + date.formatted(date: .abbreviated, time: .omitted)
    }

    private func first(_ c: KeyCertificate) -> some View {
        let (state, tone) = standing(c)
        return Item(hasNoWords(c.name) ? "Certificate" : c.name, end(c), icon: .badgeCheck)
            .controls {
                Pill(state, tone)
                IconAction(.trash, "Remove the certificate") { onChange(false) }
            }
    }
}

private struct AddCertificate: View {
    let state: AppState
    let key: SshKey
    let close: () -> Void
    @State private var text = ""
    @State private var error: String?

    init(state: AppState, key: SshKey, close: @escaping () -> Void) {
        self.state = state
        self.key = key
        self.close = close
    }

    var body: some View {
        Ask("Certificate for \(key.name)", confirm: "Add", enabled: !hasNoWords(text), outside: false, onConfirm: { add() }, onDismiss: close) {
            BodyText("The file you got for the public key. Its name often ends in -cert.pub.", goatty.muted.c)
            Field(
                Binding(get: { text }, set: { typed($0) }), "Certificate", placeholder: "ssh-ed25519-cert-v01@openssh.com",
                error: error, lines: 4, mono: true
            )
            FromComputer(state: state, narrow: true) {
                text = $0.trimmingCharacters(in: .whitespacesAndNewlines)
                error = nil
            }
        }
    }

    private func typed(_ new: String) {
        guard new != text else { return }
        text = new
        error = nil
    }

    private func add() {
        state.run({ [core = state.core, id = key.id, text = text] () throws -> SshKey in
            let added = try core.app.addCertificate(key: id, text: text)
            core.reread(.keys)
            return added
        }, done: { _ in
            close()
            state.say("\(key.name) has a certificate now")
        }, failed: { error = $0.words })
    }
}

struct Qr: View {
    let text: String
    var what: String
    @Environment(\.window) private var window

    init(text: String, what: String = "The public key as a QR code") {
        self.text = text
        self.what = what
    }

    var body: some View {
        let side: CGFloat = window.low ? 220 : 280
        VStack {
            if let picture = Self.picture(text) {
                // The squares stay sharp.
                Image(uiImage: picture).interpolation(.none).resizable().scaledToFit().padding(12)
                    .background(Color.white, in: .round(Round.medium)).frame(maxWidth: side)
                    .accessibilityLabel(what)
            }
        }
        .frame(maxWidth: .infinity)
    }

    /// One point for each square of the code.
    private static func picture(_ text: String) -> UIImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(text.utf8)
        filter.correctionLevel = "L"
        guard let out = filter.outputImage, let image = CIContext().createCGImage(out, from: out.extent) else { return nil }
        return UIImage(cgImage: image)
    }
}
