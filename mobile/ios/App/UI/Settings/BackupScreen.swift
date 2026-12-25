import SwiftUI
import UniformTypeIdentifiers

private struct SavedFile: FileDocument {
    static var readableContentTypes: [UTType] { [.json] }
    let text: String

    init(_ text: String) { self.text = text }

    init(configuration: ReadConfiguration) throws {
        text = String(decoding: configuration.file.regularFileContents ?? Data(), as: UTF8.self)
    }

    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: Data(text.utf8))
    }
}

private struct Restoring {
    let text: String
    let found: BackupContents
}

private struct Desktop {
    let host: String
    let found: DesktopSettings
}

@MainActor
struct BackupScreen: View {
    let state: AppState
    @State private var withHost = true
    @State private var picking = false
    @State private var noneThere = false
    @State private var restoring: Restoring?
    @State private var desktop: Desktop?
    @State private var saved: SavedFile?
    @State private var saving = false
    @State private var opening = false

    init(state: AppState) { self.state = state }

    private var host: HostView? {
        let id = state.setupHost
        return state.core.hosts.first { $0.host.id == id }
    }

    private var setup: HostSetup? { host.flatMap { state.core.setups[$0.host.id] } }
    private var name: String? { host.map { state.core.hosts.nameOf($0.host) } }
    private var ready: Bool { setup?.state == .ready }
    private var connected: [HostView] { state.core.hosts.filter { $0.phase == .connected } }

    private struct Load: Equatable {
        let id: String?
        let connected: Bool
    }

    var body: some View {
        Page("Backup", onBack: { state.back() }) {
            SectionTitle("Save")
            save
            SectionTitle("Bring in")
            bringIn
            SectionTitle("Undo")
            RowGroup {
                Item("Earlier versions", "Of a host's shell settings", icon: .history, onClick: { state.go(.versions) }).trailing { Leads() }
            }
        }
        .task(id: Load(id: host?.host.id, connected: host?.phase == .connected)) {
            guard let id = host?.host.id else { return }
            state.edit({ [core = state.core] in core.app.loadSetup(host: id) })
        }
        .ask($noneThere) {
            Ask("No computer is connected", confirm: nil, dismiss: "Close", onDismiss: { noneThere = false }) {
                BodyText("Connect to the one you use goatty on, then try again.")
            }
        }
        .bottom($picking) { leave in
            SheetTitle("Copy from")
            RowGroup {
                ForEach(connected) { h in
                    ChoiceItem(state.core.hosts.nameOf(h.host), selected: false, icon: .monitor) { leave { lookAt(h.host.id) } }
                }
            }
            .padding(.horizontal, 12)
        }
        .ask(of: $desktop) { d in
            DesktopQuestion(d: d.found, onDismiss: { desktop = nil }) { theme, shortcuts, commands in
                desktop = nil
                take(d.host, theme, shortcuts, commands)
            }
        }
        .ask(of: $restoring) { r in
            RestoreQuestion(b: r.found, host: ready ? name : nil, onDismiss: { restoring = nil }) { here, there in
                restoring = nil
                restore(r.text, here, there)
            }
        }
    }

    private var save: some View {
        RowGroup {
            if ready {
                SwitchItem("With the shell's settings", "Of \(name ?? "")", on: withHost) { withHost = $0 }
            }
            Item("Save to a file", "No passwords, keys or hosts are in it", icon: .save, onClick: { export() })
                .fileExporter(isPresented: $saving, document: saved, contentType: .json, defaultFilename: "goatty-settings.json") { result in
                    switch result {
                    case .success: state.say("Saved")
                    case .failure(let error): state.say(error.words)
                    }
                }
        }
    }

    private var bringIn: some View {
        RowGroup {
            Item("Restore from a file", "One of this app, or of goatty on a computer", icon: .upload, onClick: { opening = true })
                .trailing { Leads() }
                .fileImporter(isPresented: $opening, allowedContentTypes: [.data]) { result in
                    switch result {
                    case .success(let url): read(url)
                    case .failure(let error): state.say(error.words)
                    }
                }
            Item("Copy from a computer", "Theme, shortcuts and custom commands", icon: .monitor, onClick: {
                if connected.isEmpty { noneThere = true } else { picking = true }
            })
            .trailing { Leads() }
        }
    }

    private func export() {
        let id: String? = ready && withHost ? setup?.hostId : nil
        state.run({ [core = state.core] in try core.app.exportSettings(host: id) }, done: { text in
            saved = SavedFile(text)
            saving = true
        })
    }

    private func read(_ url: URL) {
        state.run({ [core = state.core] () throws -> Restoring in
            let text = try readTextFile(url).text
            return Restoring(text: text, found: try core.app.readBackup(text: text))
        }, done: { restoring = $0 })
    }

    private func lookAt(_ id: String) {
        state.run({ [core = state.core] in try core.app.lookAtDesktop(host: id) }, done: { found in desktop = Desktop(host: id, found: found) })
    }

    private func take(_ id: String, _ theme: Bool, _ shortcuts: Bool, _ commands: Bool) {
        state.run({ [core = state.core] in
            try core.app.useDesktop(host: id, theme: theme, shortcuts: shortcuts, commands: commands)
            core.reread(.settings)
        }, done: { _ in state.say("Copied to this phone") })
    }

    private func restore(_ text: String, _ here: Bool, _ there: Bool) {
        let id: String? = there ? setup?.hostId : nil
        state.run({ [core = state.core] in
            try core.app.restoreSettings(text: text, app: here, host: id)
            core.reread(.settings)
            core.reread(.setup)
        }, done: { _ in state.say("Restored") })
    }
}

@MainActor
struct DesktopQuestion: View {
    let d: DesktopSettings
    let onDismiss: () -> Void
    let onUse: (Bool, Bool, Bool) -> Void
    @State private var theme = true
    @State private var shortcuts: Bool
    @State private var commands: Bool

    init(d: DesktopSettings, onDismiss: @escaping () -> Void = {}, onUse: @escaping (Bool, Bool, Bool) -> Void = { _, _, _ in }) {
        self.d = d
        self.onDismiss = onDismiss
        self.onUse = onUse
        _shortcuts = State(initialValue: d.shortcuts > 0)
        _commands = State(initialValue: d.commands > 0)
    }

    var body: some View {
        Ask("Copy to this phone", confirm: "Copy", enabled: theme || shortcuts || commands, onConfirm: { onUse(theme, shortcuts, commands) }, onDismiss: onDismiss) {
            RowGroup {
                SwitchItem("Theme", d.theme, on: theme) { theme = $0 }
                SwitchItem("Shortcuts", count(Int(d.shortcuts), what: "change", none: "None changed"), on: shortcuts, enabled: d.shortcuts > 0) { shortcuts = $0 }
                SwitchItem("Custom commands", count(Int(d.commands), what: "command", none: "None there"), on: commands, enabled: d.commands > 0) { commands = $0 }
            }
        }
    }
}

@MainActor
struct RestoreQuestion: View {
    let b: BackupContents
    let host: String?
    let onDismiss: () -> Void
    let onRestore: (Bool, Bool) -> Void
    @State private var here: Bool
    @State private var there: Bool

    init(b: BackupContents, host: String?, onDismiss: @escaping () -> Void = {}, onRestore: @escaping (Bool, Bool) -> Void = { _, _ in }) {
        self.b = b
        self.host = host
        self.onDismiss = onDismiss
        self.onRestore = onRestore
        _here = State(initialValue: b.app)
        _there = State(initialValue: b.host && !b.app && host != nil)
    }

    var body: some View {
        Ask("Use these settings?", confirm: "Restore", enabled: here || there, onConfirm: { onRestore(here, there) }, onDismiss: onDismiss) {
            RowGroup {
                if b.app { SwitchItem("This app", "Replaces how it looks and works now", on: here) { here = $0 } }
                if b.host { shell }
            }
            if !b.problems.isEmpty {
                NoticeCard(goatty.warningTone, "Not all of it is understood", b.problems.prefix(3).joined(separator: "\n"), icon: .triangleAlert)
            }
        }
    }

    private var shell: some View {
        let detail = host.map { "Replaces the settings on \($0)" } ?? "Connect to its host first"
        return SwitchItem("The shell", detail, on: there, enabled: host != nil) { there = $0 }
    }
}
