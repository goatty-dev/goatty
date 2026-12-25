import Foundation

/// What was written in the composer: a draft for each session, and what was
/// sent. Only on this phone, and in no backup.
struct Drafts {
    private static let dir: URL = {
        var dir = URL.applicationSupportDirectory.appendingPathComponent("composer")
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        var no = URLResourceValues()
        no.isExcludedFromBackup = true
        try? dir.setResourceValues(no)
        return dir
    }()
    private static let history = dir.appendingPathComponent("history.json")

    private func file(_ host: String, _ session: UInt64) -> URL { Self.dir.appendingPathComponent("\(host)-\(session).txt") }

    func load(_ host: String, _ session: UInt64) -> String { (try? String(contentsOf: file(host, session), encoding: .utf8)) ?? "" }

    func save(_ host: String, _ session: UInt64, _ text: String) {
        let f = file(host, session)
        if text.isEmpty { try? FileManager.default.removeItem(at: f) } else { try? Data(text.utf8).write(to: f, options: .atomic) }
    }

    func history() -> [String] { (try? JSONDecoder().decode([String].self, from: Data(contentsOf: Self.history))) ?? [] }

    /// Newest first, each text once.
    func sent(_ text: String) {
        if text.allSatisfy(\.isWhitespace) || text.count > 20_000 { return }
        let all = Array(([text] + history().filter { $0 != text }).prefix(50))
        try? JSONEncoder().encode(all).write(to: Self.history, options: .atomic)
    }

    func forgetHistory() { try? FileManager.default.removeItem(at: Self.history) }
}
