import SwiftUI

struct HostsScreen: View {
    let state: AppState

    var body: some View {
        HostsPage(
            hosts: state.core.hosts,
            onHost: { open($0) },
            onShell: { state.open(.shell(host: $0.host.id, cwd: nil)) },
            onEdit: { state.go(.editHost($0.host.id)) },
            onAdd: { state.go(.addHost) },
            onKeys: { state.go(.keys) },
            onShare: { state.go(.shareHosts) }
        )
    }

    private func open(_ h: HostView) {
        let id = h.host.id
        let connect = switch h.phase {
        case .idle, .failed: true
        default: false
        }
        if connect { state.run { [core = state.core] in core.app.connect(id: id) } }
        state.go(.host(id))
    }
}

struct HostsPage: View {
    let hosts: [HostView]
    var onHost: (HostView) -> Void = { _ in }
    var onShell: (HostView) -> Void = { _ in }
    var onEdit: (HostView) -> Void = { _ in }
    var onAdd: () -> Void = {}
    var onKeys: () -> Void = {}
    var onShare: () -> Void = {}

    private var sharable: Bool { hosts.contains { $0.phase == .connected && $0.host.way != .shell && $0.host.id != DEMO } }

    var body: some View {
        Page("Hosts", big: true) {
            if hosts.isEmpty {
                EmptyNote(.server, "No hosts yet", "Any computer you reach over SSH or Tailscale.") {
                    PrimaryButton("Add a host", .plus, action: onAdd)
                }
            } else {
                RowGroup {
                    ForEach(hosts.computers()) { row($0) }
                }
            }
        }
        .actions {
            if sharable { IconAction(.qrCode, "Add a device to your hosts", action: onShare) }
            IconAction(.keyRound, "SSH keys", action: onKeys)
            if !hosts.isEmpty { IconAction(.plus, "Add a host", tint: goatty.accentText.c, action: onAdd) }
        }
    }

    @ViewBuilder private func row(_ h: HostView) -> some View {
        let item = Item(hosts.nameAbove(h.host, hosts.wayTo), hosts.wayTo(h.host), titleLines: 1, detailLines: 1, onLongClick: { onEdit(h) }, onClick: { onHost(h) })
            .leading { HostTile(host: h) }
        if h.phase == .connected {
            item.controls {
                if !h.sessions.isEmpty { Pill("\(h.sessions.count)", icon: .squareTerminal) }
                IconAction(.plus, "New shell on \(hosts.nameOf(h.host))", tint: goatty.text.c) { onShell(h) }
            }
        } else {
            item.trailing { status(h) }
        }
    }

    @ViewBuilder private func status(_ h: HostView) -> some View {
        switch h.phase {
        case .failed: Pill("Failed", goatty.dangerTone)
        case .needsUser: Pill("Sign in", goatty.warningTone)
        case .needsDaemon: Pill("Set up", goatty.warningTone)
        default: if h.busy { Spinner() }
        }
    }
}
