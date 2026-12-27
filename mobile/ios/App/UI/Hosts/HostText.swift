import SwiftUI

extension Host {
    var label: String { name.hostBlank ? address : name }

    var route: String {
        if way == .tailscale { return address }
        let end = port == 22 ? "" : ":\(port)"
        return "\(user)@\(address)" + end
    }

    /// How a paired host is reached. `near`: it was in the same network just now.
    func pairedWay(_ near: Bool) -> String { near || !onTailnet ? "In the same network" : "Over Tailscale" }

    var onTailnet: Bool { tailnet.map { !$0.dns.isEmpty || !$0.address.isEmpty } ?? true }

    var onLan: Bool { !(tailnet?.lan.isEmpty ?? true) }
}

private extension Host {
    /// What only this one of the hosts with its name has. Nil: nothing short, so they are numbered.
    func apart(_ same: [Host]) -> String? {
        let others = same.filter { $0.id != id }
        let kinds: [(Host) -> String?] = [
            { $0.way != .tailscale ? "SSH" : $0.onTailnet ? "Tailscale" : "Nearby" },
            { $0.way != .tailscale && !$0.user.hostBlank ? $0.user : nil },
            { $0.way != .tailscale ? "port \($0.port)" : nil },
        ]
        for of in kinds {
            if let mine = of(self), !others.contains(where: { of($0) == mine }) { return mine }
        }
        return nil
    }
}

private extension String {
    var hostBlank: Bool { trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
}

extension [HostView] {
    /// Its name. When others have the same one, with the least that tells it apart: `box (SSH)`.
    func nameOf(_ host: Host) -> String {
        let same = namesakes(host)
        if !same.contains(where: { $0.id != host.id }) { return host.label }
        let number = (same.firstIndex(where: { $0.id == host.id }) ?? -1) + 1
        return "\(host.label) (\(host.apart(same) ?? String(number)))"
    }

    /// Its name above a line with its `detail`, which often tells hosts with the same name apart already.
    func nameAbove(_ host: Host, _ detail: (Host) -> String) -> String {
        let same = namesakes(host)
        let mine = detail(host)
        let told = host.apart(same) != nil && !same.contains(where: { $0.id != host.id && detail($0) == mine })
        return told ? host.label : nameOf(host)
    }

    private func namesakes(_ host: Host) -> [Host] { map(\.host).filter { $0.label == host.label } }

    /// The host that `host` is reached through.
    func through(_ host: Host) -> String? {
        guard let id = host.jump, let via = first(where: { $0.host.id == id }) else { return nil }
        return nameOf(via.host)
    }

    /// For a line in a list, where a long name in Tailscale has no room.
    func wayTo(_ host: Host) -> String {
        if host.way != .tailscale {
            if let via = through(host) { return "Through \(via)" }
            return host.route
        }
        if host.name.hostBlank { return host.route }
        return host.pairedWay(first(where: { $0.host.id == host.id })?.near == true)
    }
}

extension HostView {
    /// A connection's state in a few words.
    func words() -> String {
        switch phase {
        case .idle: "Not connected"
        case .connecting: "Connecting"
        case .connected: "Connected"
        case .reconnecting: tailscaleOff ? "Tailscale is off" : "Reconnecting"
        case .needsUser: "Needs you to sign in"
        case .failed(_, let kind): failureWords(kind)
        case .needsDaemon: "Needs goattyd"
        case .installing: "Installing goattyd"
        }
    }

    private func failureWords(_ kind: FailureKind) -> String {
        switch kind {
        case .hostKeyChanged: "Its key has changed"
        case .hostKeyUnexpected: "Not the key its code said"
        case .denied: "Sign-in refused"
        case .tailscale: "Tailscale is off"
        case .notPaired: "Not paired anymore"
        default: "Couldn't connect"
        }
    }

    /// Something is going on that ends by itself.
    var busy: Bool {
        switch phase {
        case .connecting, .installing: true
        case .reconnecting: !tailscaleOff
        default: false
        }
    }

    func icon() -> Icon {
        switch os {
        case "macos": .command
        case "linux": .linux
        default: .monitor
        }
    }

    @MainActor func color() -> Color {
        switch phase {
        case .connected: goatty.success.c
        case .connecting, .reconnecting, .installing: goatty.warning.c
        case .failed: goatty.danger.c
        case .needsUser, .needsDaemon: goatty.warning.c
        case .idle: goatty.faint.c
        }
    }
}

extension InstallStep {
    func words() -> String {
        switch self {
        case .hostDownload: "The host downloads goattyd"
        case .phoneDownload: "Downloading goattyd"
        case .upload: "Copying goattyd to the host"
        case .start: "Starting goattyd"
        }
    }
}

extension PaneView {
    @MainActor func color() -> Color {
        switch link {
        case .lost, .exited: return goatty.faint.c
        case .connected: break
        default: return goatty.warning.c
        }
        switch report?.state {
        case .blocked?: return goatty.warning.c
        case .error?: return goatty.danger.c
        case .working?: return goatty.accent.c
        default: return goatty.success.c
        }
    }
}

/// A path with the home directory as `~`, short enough for one line.
func shortPath(_ path: String) -> String {
    path.replacingOccurrences(of: "^(/home/[^/]+|/Users/[^/]+|/root)(?=/|$)", with: "~", options: .regularExpression)
}

extension SessionView {
    func name() -> String { nameOf(title, process: process, cwd: cwd) }
}

/// In the app's language, not the phone's: `1.3 MB`.
func size(_ bytes: UInt64) -> String {
    let units = ["B", "kB", "MB", "GB", "TB"]
    var n = Double(bytes)
    var unit = 0
    while n >= 999.5 && unit < units.count - 1 {
        n /= 1000
        unit += 1
    }
    let format = unit == 0 || n >= 99.95 ? "%.0f" : "%.1f"
    var number = String(format: format, n)
    if number.hasSuffix(".0") { number.removeLast(2) }
    return number + " " + units[unit]
}

/// How long ago, for something that happened at `at` (Unix time).
func ago(_ at: UInt64, now: Int64 = Int64(Date().timeIntervalSince1970)) -> String {
    let s = max(0, now - Int64(clamping: at))
    if s < 90 { return "Just now" }
    if s < 90 * 60 { return "\((s + 30) / 60) min ago" }
    if s < 36 * 3600 { return "\((s + 1800) / 3600) h ago" }
    return "\((s + 43_200) / 86_400) days ago"
}
