import Foundation

let SCHEME = "goatty://"

/// Where a `goatty://` link leads. Anyone can make one, so all they do is show
/// a page: they never connect, run or change anything. The desktop's names for
/// the pages work too. Nil: this app doesn't know it.
func linkTarget(_ link: String) -> Screen? {
    guard link.utf16.count <= 2048, link.lowercased().hasPrefix(SCHEME) else { return nil }
    let path = String(link.dropFirst(SCHEME.count))
    let odd = path.unicodeScalars.contains { c in
        c.properties.isWhitespace || c.value < 0x20 || (0x7f...0x9f).contains(c.value) || "@:#%".unicodeScalars.contains(c)
    }
    if odd || path.contains("..") { return nil }
    var page = String(path.split(separator: "?", omittingEmptySubsequences: false).first ?? "")
    while page.hasSuffix("/") { page.removeLast() }
    let parts = page.lowercased().split(separator: "/", omittingEmptySubsequences: false).map { String($0) }
    if parts.first != "settings" || parts.count > 2 { return nil }
    if parts.count < 2 { return .settings }
    return settingsTarget(parts[1])
}

private func slug(_ text: String) -> String { text.lowercased().replacingOccurrences(of: " ", with: "-") }

/// `keyBar` as words: "key bar".
private func spaced(_ name: String) -> String {
    name.map { $0.isUppercase ? " \($0)" : String($0) }.joined()
}

private func settingsTarget(_ page: String) -> Screen? {
    if let found = SettingsPage.allCases.first(where: { slug($0.title) == page || slug(spaced(String(describing: $0))) == page }) {
        return .settingsOf(found)
    }
    switch page {
    case "theme", "themes": return .themes
    case "font", "fonts": return .fonts
    case "keys", "ssh", "ssh-keys": return .keys
    case "about": return .about
    case "hosts": return .hosts
    case "mouse-and-clipboard", "terminal": return .settingsOf(.clipboard)
    case "workspace": return .settingsOf(.tabs)
    case "shortcuts", "keybindings": return .settingsOf(.keyboard)
    case "network": return .settingsOf(.data)
    case "diagnostics": return .settingsOf(.troubleshooting)
    default: return nil
    }
}

extension AppState {
    func follow(_ link: String) {
        // A code that the phone's own camera app found. It's asked about first.
        if link.hasPrefix("goatty-pair:") || link.hasPrefix("goatty-ssh:") { return useCode(link) }
        guard let to = linkTarget(link) else { return say("goatty doesn't know this link. Maybe it needs an update.") }
        if PLACES.contains(to) && atPlace { goTo(to) } else { go(to) }
    }
}
