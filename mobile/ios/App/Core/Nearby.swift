import Foundation
import Network

/// What computers with goatty call themselves in a network (DNS-SD).
private let service = "_goatty._tcp"

/// The computers with goatty around the phone.
struct Around: Equatable, Sendable {
    /// The phone is in a network that can have some.
    var network = true
    /// Whoever is there had the time to answer.
    var sure = false
    var found: [Nearby] = []
    /// The user doesn't let the app look around, in the phone's settings.
    var refused = false
}

/// Looks around for as long as somebody goes through it.
extension Core {
    func around() -> AsyncStream<Around> {
        AsyncStream { out in
            let task = Task.detached { [self] in
                let ears = await Ears()
                defer { Task { @MainActor in ears.stop() } }
                let start = ContinuousClock.now
                while !Task.isCancelled {
                    let (asked, refused) = await (ears.adverts, ears.refused)
                    let found = asked.isEmpty ? [] : app.lookNearby(adverts: asked)
                    out.yield(Around(network: Interfaces.isInNetwork, sure: start.duration(to: .now) > .seconds(4), found: found, refused: refused))
                    // Pairing opens and closes there without another word.
                    for _ in 0..<15 {
                        try? await Task.sleep(for: .milliseconds(200))
                        if Task.isCancelled { break }
                        let now = await (ears.adverts, ears.refused)
                        if now != (asked, refused) { break }
                    }
                }
                out.finish()
            }
            out.onTermination = { _ in task.cancel() }
        }
    }

    /// Finds saved hosts again that have another address by now, while one isn't reached.
    func findLost() async {
        while !Task.isCancelled {
            let look = Task { for await _ in around() {} }
            try? await Task.sleep(for: .seconds(15))
            look.cancel()
            try? await Task.sleep(for: .seconds(60))
        }
    }
}

/// What's said in the networks the phone is in. Nothing is asked of anyone yet.
@MainActor
private final class Ears: NSObject, @preconcurrency NetServiceDelegate {
    private let browser = NWBrowser(for: .bonjourWithTXTRecord(type: service, domain: nil), using: .init())
    private var found: [String: NetService] = [:]
    private var heard: [String: [Advert]] = [:]
    private(set) var refused = false
    var adverts: [Advert] { heard.keys.sorted().flatMap { heard[$0] ?? [] } }

    override init() {
        super.init()
        browser.stateUpdateHandler = { [weak self] state in
            MainActor.assumeIsolated {
                switch state {
                // kDNSServiceErr_PolicyDenied
                case .waiting(.dns(-65570)), .failed(.dns(-65570)): self?.refused = true
                case .ready: self?.refused = false
                case .failed(let e): appLog.warning("looking for computers failed: \(e)")
                default: break
                }
            }
        }
        browser.browseResultsChangedHandler = { [weak self] results, _ in
            MainActor.assumeIsolated { self?.there(results) }
        }
        browser.start(queue: .main)
    }

    private func there(_ results: Set<NWBrowser.Result>) {
        var names = Set<String>()
        for r in results {
            guard case .service(let name, let type, let domain, _) = r.endpoint else { continue }
            names.insert(name)
            // Asked again when it says something else: it may have moved.
            found[name]?.stop()
            let s = NetService(domain: domain, type: type, name: name)
            found[name] = s
            s.delegate = self
            s.resolve(withTimeout: 5)
        }
        for gone in Set(found.keys).subtracting(names) {
            found.removeValue(forKey: gone)?.stop()
            heard[gone] = nil
        }
    }

    func netServiceDidResolveAddress(_ s: NetService) {
        let txt = s.txtRecordData().map(NetService.dictionary(fromTXTRecord:)) ?? [:]
        guard let key = txt["k"].flatMap({ String(data: $0, encoding: .utf8) }), let port = UInt16(exactly: s.port) else { return }
        heard[s.name] = (s.addresses ?? []).compactMap { data in
            var host = [CChar](repeating: 0, count: Int(NI_MAXHOST))
            let ok = data.withUnsafeBytes { raw in
                guard let at = raw.bindMemory(to: sockaddr.self).baseAddress, Int32(at.pointee.sa_family) == AF_INET else { return false }
                return getnameinfo(at, socklen_t(data.count), &host, socklen_t(host.count), nil, 0, NI_NUMERICHOST) == 0
            }
            return ok ? Advert(address: String(cString: host), port: port, key: key) : nil
        }
    }

    func stop() {
        browser.cancel()
        found.values.forEach { $0.stop() }
    }
}

extension HostView {
    /// It was in the phone's network once, and isn't reached.
    var isLost: Bool {
        guard let peer = host.tailnet, !peer.lan.isEmpty else { return false }
        return switch phase {
        case .reconnecting: true
        case .failed(_, let kind): kind == .network || kind == .tailscale
        default: false
        }
    }
}
