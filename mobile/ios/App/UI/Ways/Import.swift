import SwiftUI
import UniformTypeIdentifiers

/// A text file the user picked. None of these is longer than `most`.
func readText(_ url: URL, most: Int = 1024 * 1024) throws -> String {
    let scoped = url.startAccessingSecurityScopedResource()
    defer { if scoped { url.stopAccessingSecurityScopedResource() } }
    let file = try FileHandle(forReadingFrom: url)
    defer { try? file.close() }
    var data = Data()
    while data.count <= most {
        guard let more = try file.read(upToCount: most + 1 - data.count), !more.isEmpty else { break }
        data.append(more)
    }
    if data.count > most { throw CoreError.Failed(why: "This file is too large to be the right one.") }
    return String(decoding: data, as: UTF8.self)
}

/// Two ways for a file from a computer to get here.
struct FromComputer: View {
    let state: AppState
    var narrow: Bool
    let onText: (String) -> Void
    @State private var picking = false

    init(state: AppState, narrow: Bool = false, onText: @escaping (String) -> Void) {
        self.state = state
        self.narrow = narrow
        self.onText = onText
    }

    var body: some View {
        HStack(spacing: 8) {
            QuietButton("Paste", .clipboardPaste, wide: true) { onText(pasted()) }
            if narrow {
                QuietButton("Open", .folderOpen, wide: true) { picking = true }
            } else {
                PrimaryButton("Open file", .folderOpen, wide: true) { picking = true }
            }
        }
        // A `.ssh/config` has no extension.
        .fileImporter(isPresented: $picking, allowedContentTypes: [.data, .text, .item]) { result in
            guard case .success(let url) = result else { return }
            state.run({ try readText(url) }, done: { onText($0) })
        }
    }
}

// ---- ~/.ssh/config ----

struct ImportScreen: View {
    let state: AppState
    // A file can be long, and it's quick to open again: nothing for the saved state.
    @State private var text = ""
    @State private var found: FoundHosts?
    @State private var picked = Set<String>()
    @State private var chosen: [String: String] = [:]
    @State private var user = ""
    @State private var error: String?
    @State private var busy = false

    init(state: AppState) { self.state = state }

    var body: some View {
        ImportPage(
            found: found, picked: picked, keys: state.core.keys, chosen: chosen, user: user, error: error, busy: busy,
            onBack: { if found != nil { found = nil } else { state.back() } },
            onPick: { name, on in pick(name, on) },
            onUser: {
                if $0 != user {
                    user = $0
                    error = nil
                }
            },
            onKey: { file, key in chosen[file] = key },
            onAdd: { add() }
        ) {
            FromComputer(state: state) { read($0) }
        }
        .task(id: found) {
            let files = Set(found?.hosts.compactMap { $0.keyFile } ?? [])
            let core = state.core
            chosen = await offMain { () -> [String: String] in
                var all: [String: String] = [:]
                for f in files { if let key = core.app.guessKey(file: f) { all[f] = key } }
                return all
            }
        }
    }

    private func pick(_ name: String, _ on: Bool) {
        if on {
            picked.insert(name)
        } else {
            picked.remove(name)
        }
    }

    private func read(_ content: String) {
        state.run({ [core = state.core] in try core.app.readSshConfig(text: content) }, done: { result in
            if result.hosts.isEmpty {
                error = "There are no hosts in this file."
            } else {
                text = content
                error = nil
                picked = Set(result.hosts.filter { !$0.known }.map { $0.alias })
                found = result
            }
        }, failed: { error = $0.words })
    }

    private func add() {
        let choices = chosen.map { KeyChoice(file: $0.key, key: $0.value) }
        let names = Array(picked)
        busy = true
        state.run({ [core = state.core, text = text, user = user] () throws -> [String] in
            let ids = try core.app.importHosts(text: text, names: names, user: user, keys: choices)
            core.reread(.hosts)
            return ids
        }, done: { ids in
            state.say(ids.count == 1 ? "Added 1 host" : "Added \(ids.count) hosts")
            state.toHosts()
        }, failed: { e in
            busy = false
            error = e.words
        })
    }
}

struct ImportPage<Source: View>: View {
    let found: FoundHosts?
    var picked: Set<String> = []
    var keys: [SshKey] = []
    /// Which key stands for which file.
    var chosen: [String: String] = [:]
    var user = ""
    var error: String?
    var busy = false
    var onBack: () -> Void = {}
    var onPick: (String, Bool) -> Void = { _, _ in }
    var onUser: (String) -> Void = { _ in }
    var onKey: (_ file: String, _ key: String?) -> Void = { _, _ in }
    var onAdd: () -> Void = {}
    @ViewBuilder var source: Source

    var body: some View {
        if let found {
            Page("Import hosts", onBack: onBack) { list(found) }
                .bottom(!found.hosts.allSatisfy({ $0.known })) { addButton }
        } else {
            Page("Import hosts", onBack: onBack) { empty }
                .bottom { source }
        }
    }

    @ViewBuilder private var empty: some View {
        EmptyNote(.laptop, "Bring your SSH config", "The computer you usually connect from has your hosts in this file:")
        CodeBlock("~/.ssh/config")
        BodyText("Send the file to this phone, or copy its text. It has no passwords or keys in it.", goatty.muted.c)
        if let error { BodyText(error, goatty.dangerTone.front) }
    }

    private var addButton: some View {
        let label = picked.isEmpty ? "Choose hosts to add" : picked.count == 1 ? "Add 1 host" : "Add \(picked.count) hosts"
        let icon: Icon? = picked.isEmpty ? nil : .plus
        return PrimaryButton(label, icon, wide: true, enabled: !picked.isEmpty, busy: busy, action: onAdd)
    }

    /// The key files of the hosts that are picked, each once.
    private func files(_ taken: [FoundHost]) -> [String] {
        var all: [String] = []
        for file in taken.compactMap({ $0.keyFile }) where !all.contains(file) { all.append(file) }
        return all
    }

    @ViewBuilder private func list(_ found: FoundHosts) -> some View {
        let taken = found.hosts.filter { picked.contains($0.alias) }
        if found.hosts.allSatisfy({ $0.known }) { BodyText("You already have all of these.", goatty.muted.c) }
        RowGroup {
            ForEach(found.hosts, id: \.self) { h in
                FoundRow(host: h, on: picked.contains(h.alias), onChange: { onPick(h.alias, $0) })
            }
        }
        if taken.contains(where: { $0.needsUser }) {
            Field(Binding(get: { user }, set: { onUser($0) }), "User on hosts that don't name one", error: error, kind: .code)
        } else if let error {
            BodyText(error, goatty.dangerTone.front)
        }
        keyChoices(files(taken))
        if !found.includes.isEmpty { includes(found.includes) }
        if found.conditions > 0 { BodyText("Parts of the file only count under conditions (Match). Those were left out.", goatty.muted.c) }
    }

    @ViewBuilder private func keyChoices(_ files: [String]) -> some View {
        if !files.isEmpty {
            SectionTitle("Their keys")
            BodyText(keys.isEmpty ? "The file only names keys. Import them under SSH keys, or sign in with passwords." : "The file only names keys. Choose the one on this phone.", goatty.muted.c)
            if !keys.isEmpty {
                RowGroup {
                    ForEach(files, id: \.self) { f in
                        ChoiceRow(f, options, chosen: chosen[f], icon: .fileKey) { onKey(f, $0) }
                    }
                }
            }
        }
    }

    private var options: [Option<String?>] {
        let none = Option<String?>(nil, "None", "Asks for a password")
        return [none] + keys.map { Option<String?>($0.id, $0.name) }
    }

    private func includes(_ files: [String]) -> some View {
        let text = "Hosts in them aren't listed here. Import them one by one:\n" + files.joined(separator: "\n")
        return NoticeCard(goatty.accentTone, "It includes other files", text, icon: .fileText)
    }
}

private struct FoundRow: View {
    let host: FoundHost
    let on: Bool
    let onChange: (Bool) -> Void

    var body: some View {
        if host.known {
            row.tile().accessibilityElement(children: .combine)
        } else {
            Button { onChange(!on) } label: { row }
                .buttonStyle(Pressed(radius: 4))
                .tile()
                .accessibilityAddTraits(on ? .isSelected : [])
        }
    }

    private var row: some View {
        HStack(spacing: 8) {
            // There's nothing to choose about one that's here already.
            if host.known {
                Glyph(.check, size: 20, tint: goatty.faint.c).frame(width: 44, height: 44)
            } else {
                mark.frame(width: 44, height: 44)
            }
            words.frame(maxWidth: .infinity, alignment: .leading)
            if host.known { Pill("Added") }
        }
        .padding(.leading, 8).padding(.trailing, 16).padding(.vertical, 8).frame(minHeight: 60).contentShape(.rect)
    }

    private var mark: some View {
        ZStack {
            RoundedRectangle(cornerRadius: 5, style: .continuous).fill(on ? goatty.primary.c : Color.clear)
            RoundedRectangle(cornerRadius: 5, style: .continuous).strokeBorder(on ? goatty.primary.c : goatty.muted.c, lineWidth: 2)
            if on { Glyph(.check, size: 14, tint: goatty.onPrimary.c) }
        }
        .frame(width: 20, height: 20)
    }

    private var way: String {
        var text = ""
        if let user = host.user { text += "\(user)@" }
        text += host.address
        if host.port != 22 { text += ":\(host.port)" }
        if !host.jumps.isEmpty { text += " through " + host.jumps.joined(separator: ", ") }
        return text
    }

    private var words: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(host.alias).style(.bodyLarge, host.known ? goatty.muted.c : goatty.text.c)
            Text(way).style(.bodyMedium, goatty.muted.c)
            if let command = host.command { Text("Runs on connect: \(command)").style(.bodySmall, goatty.muted.c) }
            if host.forwardAgent { Text("May ask to use your SSH keys").style(.bodySmall, goatty.muted.c) }
            if !host.ignored.isEmpty { Text("Without \(host.ignored.joined(separator: ", "))").style(.bodySmall, goatty.faint.c) }
        }
        .multilineTextAlignment(.leading)
    }
}

// ---- known_hosts ----

struct KnownHostsScreen: View {
    let state: AppState
    @State private var version = 0
    @State private var known: [KnownHostKey]?
    @State private var adding = false
    @State private var added: ImportedHostKeys?
    @State private var forget: KnownHostKey?

    init(state: AppState) { self.state = state }

    var body: some View {
        let names = state.core.hosts.namesOfKeys()
        KnownHostsPage(
            known: known, onBack: { state.back() }, onImport: { adding = true },
            onExport: { export() },
            onForget: { forget = $0 }, names: names
        )
        .task(id: version) {
            let core = state.core
            known = await offMain { core.app.knownHosts() }
        }
        .ask(of: $forget) { k in forgetDialog(k, names) }
        .ask($adding) { importDialog }
        .ask(of: $added) { i in ImportedDialog(i: i, onDismiss: { added = nil }) }
    }

    private func export() {
        state.run({ [core = state.core] in try core.app.exportKnownHosts() }, done: { share($0) })
    }

    private func forgetDialog(_ k: KnownHostKey, _ names: [String: String]) -> some View {
        let lines = [keyName(names, k), knownName(k.host), k.fingerprint].compactMap { $0 }.joined(separator: "\n")
        return Ask("Forget this host key?", confirm: "Forget", danger: true, onConfirm: { remove(k) }, onDismiss: { forget = nil }) {
            CodeBlock(lines)
            BodyText("The next time you connect there, the app asks you to compare its key again.")
        }
    }

    private func remove(_ k: KnownHostKey) {
        forget = nil
        state.run({ [core = state.core] in try core.app.removeKnownHost(key: k) }, done: { version += 1 })
    }

    private var importDialog: some View {
        Ask("Import host keys", confirm: nil, onDismiss: { adding = false }) {
            BodyText("Hosts you confirmed on a computer won't be asked about here again. They are in this file:")
            CodeBlock("~/.ssh/known_hosts")
            FromComputer(state: state, narrow: true) { take($0) }
        }
    }

    private func take(_ text: String) {
        adding = false
        state.run({ [core = state.core] in try core.app.importKnownHosts(text: text) }, done: { result in
            added = result
            version += 1
        })
    }
}

struct ImportedDialog: View {
    let i: ImportedHostKeys
    var onDismiss: () -> Void = {}

    private var title: String {
        switch i.added {
        case 0: "Nothing new"
        case 1: "Added 1 host key"
        default: "Added \(i.added) host keys"
        }
    }

    var body: some View {
        Ask(title, confirm: "Done", choice: false, onConfirm: onDismiss, onDismiss: onDismiss) {
            if i.known > 0 { BodyText(i.known == 1 ? "1 was here already." : "\(i.known) were here already.") }
            if i.skipped > 0 { BodyText(i.skipped == 1 ? "1 line couldn't be read." : "\(i.skipped) lines couldn't be read.") }
            conflicts
            if i.added == 0 && i.known == 0 && i.skipped == 0 && i.conflicts.isEmpty { BodyText("There are no host keys in this text.") }
        }
    }

    @ViewBuilder private var conflicts: some View {
        if !i.conflicts.isEmpty {
            BodyText("These have another key on this phone, which stays:", goatty.warningTone.front)
            ForEach(i.conflicts, id: \.self) { c in CodeBlock("\(knownName(c.host))\n\(c.fingerprint)") }
        }
    }
}

/// A host's name in a `known_hosts` file: "[box]:2222" with a port, and hashed so that nobody reads from it where one connects to.
func knownName(_ hosts: String) -> String {
    hosts.split(separator: ",", omittingEmptySubsequences: false).map { part -> String in
        let name = String(part)
        if name.hasPrefix("|1|") { return "Hidden name" }
        return name.replacingOccurrences(of: #"^\[(.*)\]:(\d+)$"#, with: "$1, port $2", options: .regularExpression)
    }
    .joined(separator: "\n")
}

extension [HostView] {
    /// What a `known_hosts` file calls each host, and what it's called here: several can be the same computer.
    func namesOfKeys() -> [String: String] {
        let saved = map { $0.host }.filter { $0.way != .tailscale }
        let groups = Dictionary(grouping: saved) { (h: Host) -> String in
            h.port == 22 ? h.address.lowercased() : "[\(h.address.lowercased())]:\(h.port)"
        }
        let named = groups.filter { group in group.value.contains { !$0.name.trimmingCharacters(in: .whitespaces).isEmpty } }
        return named.mapValues { all in all.map { nameOf($0) }.joined(separator: ", ") }
    }
}

private func keyName(_ names: [String: String], _ key: KnownHostKey) -> String? {
    key.host.split(separator: ",").lazy.compactMap { names[String($0)] }.first
}

struct KnownHostsPage: View {
    let known: [KnownHostKey]?
    var onBack: () -> Void = {}
    var onImport: () -> Void = {}
    var onExport: () -> Void = {}
    var onForget: (KnownHostKey) -> Void = { _ in }
    /// The saved hosts by what the file calls them.
    var names: [String: String] = [:]

    var body: some View {
        Page("Host keys", onBack: onBack) { content }
            .bottom {
                HStack(spacing: 8) {
                    QuietButton("Import", .download, wide: true, action: onImport)
                    QuietButton("Export", .upload, wide: true, enabled: !(known ?? []).isEmpty, action: onExport)
                }
            }
    }

    @ViewBuilder private var content: some View {
        if let known {
            if known.isEmpty {
                EmptyNote(.shieldCheck, "No host keys yet", "When you confirm a host for the first time, its key is kept here.")
            } else {
                BodyText("By these the app knows that a host is still the same one.", goatty.muted.c)
                RowGroup {
                    ForEach(known.indices, id: \.self) { i in row(known[i]) }
                }
            }
        }
    }

    private func row(_ k: KnownHostKey) -> some View {
        let name = keyName(names, k)
        let called = name ?? knownName(k.host)
        let algorithm = k.algorithm.hasPrefix("ssh-") ? String(k.algorithm.dropFirst(4)) : k.algorithm
        let lines: [String?] = [name != nil ? knownName(k.host) : nil, algorithm, k.fingerprint]
        return Item(called, lines.compactMap { $0 }.joined(separator: "\n"), detailLines: 4)
            .controls { IconAction(.trash, "Forget the key of \(called)") { onForget(k) } }
    }
}
