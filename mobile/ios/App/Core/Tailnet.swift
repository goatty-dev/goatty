import Darwin
import UIKit

/// The networks the phone is in, and which of them leads somewhere.
enum Interfaces {
    struct Interface {
        let name: String
        let index: UInt32
        /// 4 or 16 bytes.
        let address: [UInt8]
        let prefix: Int
    }

    static func all() -> [Interface] {
        var first: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&first) == 0 else { return [] }
        defer { freeifaddrs(first) }
        return sequence(first: first, next: { $0?.pointee.ifa_next }).compactMap { at in
            guard let i = at?.pointee, let address = bytes(i.ifa_addr), Int32(i.ifa_flags) & (IFF_UP | IFF_RUNNING) == IFF_UP | IFF_RUNNING, Int32(i.ifa_flags) & IFF_LOOPBACK == 0 else { return nil }
            let mask = bytes(i.ifa_netmask, as: i.ifa_addr.pointee.sa_family) ?? []
            return Interface(name: String(cString: i.ifa_name), index: if_nametoindex(i.ifa_name), address: address, prefix: mask.reduce(0) { $0 + $1.nonzeroBitCount })
        }
    }

    private static func bytes(_ at: UnsafeMutablePointer<sockaddr>?, as family: sa_family_t? = nil) -> [UInt8]? {
        guard let at else { return nil }
        switch Int32(family ?? at.pointee.sa_family) {
        case AF_INET: return at.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { withUnsafeBytes(of: $0.pointee.sin_addr) { Array($0) } }
        case AF_INET6: return at.withMemoryRebound(to: sockaddr_in6.self, capacity: 1) { withUnsafeBytes(of: $0.pointee.sin6_addr) { Array($0) } }
        default: return nil
        }
    }

    static func parse(_ address: String) -> [UInt8]? {
        var v4 = in_addr()
        if inet_pton(AF_INET, address, &v4) == 1 { return withUnsafeBytes(of: v4) { Array($0) } }
        var v6 = in6_addr()
        if inet_pton(AF_INET6, String(address.prefix { $0 != "%" }), &v6) == 1 { return withUnsafeBytes(of: v6) { Array($0) } }
        return nil
    }

    /// The phone's own address on the way to `address`: iOS shows nobody its
    /// routes, but it tells which one it would take. Nothing is sent.
    private static func own(towards address: [UInt8]) -> [UInt8]? {
        let four = address.count == 4
        let s = socket(four ? AF_INET : AF_INET6, SOCK_DGRAM, 0)
        guard s >= 0 else { return nil }
        defer { close(s) }
        var to = sockaddr_storage()
        let size = socklen_t(four ? MemoryLayout<sockaddr_in>.size : MemoryLayout<sockaddr_in6>.size)
        withUnsafeMutableBytes(of: &to) { raw in
            if four {
                var a = sockaddr_in()
                a.sin_len = UInt8(size)
                a.sin_family = sa_family_t(AF_INET)
                a.sin_port = in_port_t(22).bigEndian
                withUnsafeMutableBytes(of: &a.sin_addr) { $0.copyBytes(from: address) }
                withUnsafeBytes(of: a) { raw.copyMemory(from: $0) }
            } else {
                var a = sockaddr_in6()
                a.sin6_len = UInt8(size)
                a.sin6_family = sa_family_t(AF_INET6)
                a.sin6_port = in_port_t(22).bigEndian
                withUnsafeMutableBytes(of: &a.sin6_addr) { $0.copyBytes(from: address) }
                withUnsafeBytes(of: a) { raw.copyMemory(from: $0) }
            }
        }
        let there = withUnsafePointer(to: &to) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { connect(s, $0, size) } }
        guard there == 0 else { return nil }
        var from = sockaddr_storage()
        var length = socklen_t(MemoryLayout<sockaddr_storage>.size)
        return withUnsafeMutablePointer(to: &from) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { getsockname(s, $0, &length) == 0 ? bytes($0) : nil }
        }
    }

    /// How `address` is reached through the tunnel of the phone's VPN. An
    /// address that looks right proves nothing: cellular networks use
    /// 100.64.0.0/10 too, so only a tunnel's counts.
    static func tailnetWay(_ address: String) -> TailnetWay {
        guard let to = parse(address) else { return .elsewhere }
        let tunnels = all().filter { $0.name.hasPrefix("utun") }
        // Only Tailscale gives out its IPv6 addresses. Where IPv6 is off there, the others have to do.
        let mine = tunnels.filter { isTailnet($0.address) }
        guard !mine.isEmpty else { return .off }
        guard let own = own(towards: to), let through = tunnels.first(where: { $0.address == own && t(mine, $0) }) else { return .elsewhere }
        return .through(network: UInt64(through.index))
    }

    private static func t(_ mine: [Interface], _ i: Interface) -> Bool { mine.contains { $0.index == i.index } }

    /// How to reach `address`, a private one: the interface whose network it
    /// belongs to, 0 if the system finds the way by itself, nil if the phone
    /// isn't in its network.
    static func lanWay(_ address: String) -> UInt64? {
        guard let to = parse(address) else { return nil }
        if let i = locals().first(where: { isIn(to, $0.address, $0.prefix) }) { return UInt64(i.index) }
        // A VPN into the network at home: more than the way everything takes.
        guard let own = own(towards: to), let i = all().first(where: { $0.address == own }), ["utun", "ipsec", "ppp"].contains(where: i.name.hasPrefix) else { return nil }
        return Self.own(towards: [1, 1, 1, 1]) == own ? nil : 0
    }

    /// Wi-Fi, a cable and the phone's own hotspot.
    private static func locals() -> [Interface] {
        all().filter { i in i.address.count == 4 && ["en", "bridge", "ap"].contains { i.name.hasPrefix($0) } }
    }

    /// Whether other computers can be around.
    static var isInNetwork: Bool { !locals().isEmpty }
}

/// In 100.64.0.0/10 or fd7a:115c:a1e0::/48.
func isTailnet(_ ip: [UInt8]) -> Bool {
    switch ip.count {
    case 4: ip[0] == 100 && ip[1] & 0xC0 == 0x40
    case 16: Array(ip.prefix(6)) == [0xfd, 0x7a, 0x11, 0x5c, 0xa1, 0xe0]
    default: false
    }
}

func isIn(_ address: [UInt8], _ network: [UInt8], _ length: Int) -> Bool {
    guard address.count == network.count, (1...address.count * 8).contains(length) else { return false }
    return (0..<length).allSatisfy { i in
        let other: UInt8 = address[i / 8] ^ network[i / 8]
        return other & (UInt8(0x80) >> UInt8(i % 8)) == 0
    }
}

/// The Tailscale app.
private let tailscale = URL(string: "tailscale://")!

@MainActor var hasTailscale: Bool { UIApplication.shared.canOpenURL(tailscale) }

/// To the Tailscale app, or to where it's found.
@MainActor func openTailscale() {
    UIApplication.shared.open(tailscale) { ok in
        if !ok { UIApplication.shared.open(URL(string: "https://apps.apple.com/app/tailscale/id1470499037")!) }
    }
}
