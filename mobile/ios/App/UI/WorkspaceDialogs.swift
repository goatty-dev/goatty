import SwiftUI

/// Questions about workspaces, wherever they come from.
struct WorkspaceDialogs: View {
    let state: AppState
    /// The host picked for a new workspace, while the list of them closes.
    @State private var picked: String?

    init(state: AppState) { self.state = state }

    var body: some View {
        Color.clear.frame(width: 0, height: 0)
            .onChange(of: state.asking, initial: true) { withoutHosts() }
            .choice(choosing, "New workspace on", options, chosen: nil) { pick($0) }
            .ask(of: asked) { a in
                dialog(a).id(String(describing: a))
            }
    }

    private var hosts: [HostView] { state.core.hosts }

    private func close() { state.asking = nil }

    /// A new workspace needs a host to start on.
    private func withoutHosts() {
        if case .newWorkspace = state.asking, hosts.isEmpty {
            state.asking = nil
            state.go(.addHost)
        }
    }

    /// The one asked for, or the only one there is.
    private func startsOn(_ host: String?) -> String? {
        host ?? (hosts.count == 1 ? hosts.first?.host.id : nil)
    }

    /// Whether there's still a host to choose.
    private var needsHost: Bool {
        guard case .newWorkspace(.none) = state.asking else { return false }
        return picked == nil && hosts.count > 1
    }

    private var choosing: Binding<Bool> {
        Binding(get: { needsHost }, set: { open in
            // Closing itself after a choice isn't giving up.
            if !open, picked == nil, case .newWorkspace(.none) = state.asking { close() }
        })
    }

    private var options: [Option<String>] {
        let all = hosts
        return all.sorted { $0.host.lastUsed > $1.host.lastUsed }.map { h in
            Option<String>(h.host.id, all.nameAbove(h.host, \.route), h.host.route, icon: h.icon())
        }
    }

    private func pick(_ host: String) {
        picked = host
        // One thing over the app at a time: the list goes first.
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.45) {
            if case .newWorkspace(.none) = state.asking { state.asking = .newWorkspace(host: host) }
            picked = nil
        }
    }

    /// What there is to ask apart from the choice of a host.
    private var asked: Binding<Asking?> {
        Binding(get: {
            if case .newWorkspace(let host) = state.asking, startsOn(host) == nil { return nil }
            return state.asking
        }, set: { new in
            if new == nil { close() }
        })
    }

    @ViewBuilder private func dialog(_ a: Asking) -> some View {
        switch a {
        case .newWorkspace(let host):
            if let on = startsOn(host) { create(on) }
        case .rename(let uid, let name):
            NameDialog("Rename the workspace", start: name, placeholder: name, onDismiss: { close() }, onName: { new in rename(uid, from: name, to: new) })
        case .close(let uid, let name):
            Ask("Close \(name)?", confirm: "End everything", danger: true, dismiss: "Keep it running", onConfirm: { closeWorkspace(uid, end: true) }, onDismiss: { close() }, onOther: { closeWorkspace(uid, end: false) }) {
                BodyText("Its tabs go away on all your devices. What runs in them can end too, or keep running without a tab.")
            }
        case .detachHost(let host):
            detach(host)
        }
    }

    private func create(_ on: String) -> some View {
        let all = hosts
        let hint: String? = all.first(where: { $0.host.id == on }).map { "Starts with a shell on \(all.nameOf($0.host))" }
        return NameDialog("New workspace", start: "", placeholder: "Workspace", hint: hint, confirm: "Create", onDismiss: { close() }, onName: { name in
            close()
            state.open(.newWorkspace(host: on, name: name.isEmpty ? nil : name))
        })
    }

    private func rename(_ uid: String, from old: String, to name: String) {
        close()
        if name.isEmpty || name == old { return }
        state.run { [core = state.core] in
            try core.app.renameWorkspace(workspace: uid, name: name)
            core.reread(.workspaces)
        }
    }

    private func closeWorkspace(_ uid: String, end: Bool) {
        close()
        state.run { [core = state.core] in
            try core.app.closeWorkspace(workspace: uid, end: end)
            core.reread(.workspaces)
        }
    }

    private func detach(_ host: String) -> some View {
        let all = hosts
        let name = all.first(where: { $0.host.id == host }).map { all.nameOf($0.host) } ?? ""
        return Ask("Take \(name) out?", confirm: "Take it out", onConfirm: {
            close()
            state.act(.detachHost(host: host))
        }, onDismiss: { close() }) {
            BodyText("Its tabs leave this workspace and keep running on the host.")
        }
    }
}
