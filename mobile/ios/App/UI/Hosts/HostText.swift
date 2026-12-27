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

private extension HostView {
    /// The same for all that lead to one computer.
    var group: String { computer.isEmpty ? host.id : computer }
}

extension [HostView] {
    /// Each computer once, by the connection to show for it.
    func computers() -> [HostView] {
        var seen: Set<String> = []
        return filter { seen.insert($0.group).inserted }.map { of($0.host.id) ?? $0 }
    }

    /// The connections to the computer that `id` is one of.
    func ways(_ id: String) -> [HostView] {
        let group = computerOf(id)
        return filter { $0.group == group }
    }

    /// What stays the same for a computer, whichever connection is in use.
    func computerOf(_ id: String) -> String { first(where: { $0.host.id == id })?.group ?? id }

    /// The connection to show for the computer that `id` leads to.
    func of(_ id: String?) -> HostView? {
        guard let id else { return nil }
        let all = ways(id)
        return all.first(where: \.front) ?? all.first
    }

    /// When the computer was last used, over whichever connection.
    func lastUsed(_ host: HostView) -> UInt64 { ways(host.host.id).map(\.host.lastUsed).max() ?? host.host.lastUsed }

    /// The computers, the one that was used last first.
    func recent() -> [HostView] { computers().sorted { lastUsed($0) > lastUsed($1) } }

    /// The first connection stands for its computer, with the name that all of them have.
    private func standing(_ host: Host) -> Host {
        let all = ways(host.id).map(\.host)
        guard var first = all.first else { return host }
        first.name = (all.first(where: { !$0.name.hostBlank }) ?? first).label
        return first
    }

    /// Its name. When others have the same one, with the least that tells it apart: `box (SSH)`.
    func nameOf(_ host: Host) -> String {
        let one = standing(host)
        let same = namesakes(one)
        if !same.contains(where: { $0.id != one.id }) { return one.label }
        let number = (same.firstIndex(where: { $0.id == one.id }) ?? -1) + 1
        return "\(one.label) (\(one.apart(same) ?? String(number)))"
    }

    /// Its name above a line with its `detail`, which often tells hosts with the same name apart already.
    func nameAbove(_ host: Host, _ detail: (Host) -> String) -> String {
        let one = standing(host)
        let same = namesakes(one)
        let mine = detail(host)
        let told = one.apart(same) != nil && !same.contains(where: { $0.id != one.id && detail(of($0.id)?.host ?? $0) == mine })
        return told ? one.label : nameOf(host)
    }

    /// The computers with the name of `one`, itself among them.
    private func namesakes(_ one: Host) -> [Host] { computers().map { standing($0.host) }.filter { $0.label == one.label } }

    /// What a connection to a host with several is called. Its address says the rest.
    func wayName(_ way: HostView) -> String {
        if way.host.way == .tailscale { return way.host.pairedWay(way.near) }
        return through(way.host).map { "SSH through \($0)" } ?? "SSH"
    }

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
