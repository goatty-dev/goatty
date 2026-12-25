import Foundation

// Names for people, from what programs and shells call themselves. Many shells
// put their whole prompt into the title, with signs only their own font has.
// Every name from a terminal goes through here, so none of that gets out.

/// A name for what runs in a terminal: its title, else the program's name, else the folder's.
func nameOf(_ title: String?, process: String?, cwd: String?) -> String {
    if let title, let name = cleanName(title, cwd: cwd) { return name }
    if let process, let name = cleanName(lastPart(dropping(trim(process), "-"))) { return name }
    if let cwd {
        let folder = readable(lastPart(trimSlashes(cwd)))
        if !folder.isEmpty { return folder }
    }
    return "Shell"
}

/// `title` without its prompt; nil when there was nothing else in it. `cwd`
/// helps to recognise the folder a prompt starts with.
func cleanName(_ title: String, cwd: String? = nil) -> String? {
    let all = lines(ESCAPES.remove(title))
    // Of a prompt with several lines, the one with the command says more than the one with the folder.
    for l in all {
        if let found = COMMAND.find(l), let name = line(after(l, found), cwd) { return name }
    }
    for l in all {
        if let name = line(l, cwd) { return name }
    }
    return nil
}

/// The first line of a typed command without the prompt before it; nil if it can't be told from the prompt.
func cleanCommand(_ command: String) -> String? {
    let all = lines(ESCAPES.remove(command))
    var typed: String?
    for l in all {
        if let found = COMMAND.find(l) ?? AT_PLACE.find(l) {
            typed = after(l, found)
            break
        }
    }
    guard let typed = typed ?? all.first(where: { !trim($0).isEmpty }) else { return nil }
    // What's left with such a sign in it is a part of the prompt.
    if GLYPHS.isIn(typed) { return nil }
    var clean = readable(typed)
    for sign in ["$ ", "% ", "# "] { clean = dropping(clean, sign) }
    clean = trim(clean)
    return clean.unicodeScalars.contains(where: letterOrDigit) ? clean : nil
}

/// Text of a program over several lines, without what the app can't show.
func cleanText(_ text: String) -> String {
    lines(ESCAPES.remove(text)).map(readable).filter { !$0.isEmpty }.joined(separator: "\n")
}

/// A regular expression. Where it has to be the whole text, it says so itself.
private struct Pattern {
    private let expression: NSRegularExpression

    init(_ pattern: String, _ options: NSRegularExpression.Options = []) {
        // The patterns are written here, so one that's wrong shows at once.
        expression = try! NSRegularExpression(pattern: pattern, options: options)
    }

    private func all(_ s: String) -> NSRange { NSRange(location: 0, length: s.utf16.count) }

    /// Where it's found first, counted in UTF-16.
    func find(_ s: String) -> NSRange? { expression.firstMatch(in: s, range: all(s))?.range }

    func isIn(_ s: String) -> Bool { find(s) != nil }

    func replace(_ s: String, _ with: String) -> String {
        expression.stringByReplacingMatches(in: s, range: all(s), withTemplate: NSRegularExpression.escapedTemplate(for: with))
    }

    func remove(_ s: String) -> String { replace(s, "") }

    func split(_ s: String) -> [String] {
        let text = s as NSString
        var parts: [String] = []
        var at = 0
        for found in expression.matches(in: s, range: all(s)) {
            parts.append(text.substring(with: NSRange(location: at, length: found.range.location - at)))
            at = NSMaxRange(found.range)
        }
        parts.append(text.substring(from: at))
        return parts
    }
}

/// Private use: symbols that only patched fonts have.
private let GLYPHS = Pattern(#"[\x{E000}-\x{F8FF}\x{F0000}-\x{FFFFD}\x{100000}-\x{10FFFD}]"#)

/// Branch signs and separators, which only prompts use.
private let POWERLINE = Pattern(#"[\x{E0A0}-\x{E0D7}]"#)

private let ESCAPES = Pattern(#"\x1B(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1B]*(?:\x07|\x1B\\)?|[@-Z\\-_])"#)

/// Controls, and marks that turn the direction of what follows. Joiners stay: emoji and some scripts need them.
private let UNSEEN = Pattern(#"[\p{Cc}\x{200B}\x{2028}\x{2029}\x{202A}-\x{202E}\x{2060}\x{2066}-\x{2069}\x{FEFF}\x{FFFC}\x{FFFD}]"#)

/// Lines and blocks around a prompt.
private let FRAME = Pattern(#"^[\x{2500}-\x{259F}\s]+|[\x{2500}-\x{259F}\s]+$"#)

private let SPACES = Pattern(#"[\s\x{A0}]+"#)

/// Everything up to a sign that nothing but a prompt has.
private let COMMAND = Pattern(#"^.*?(?:[❯➜»⟩]|(?<=^|\s)λ)\s+(?=\S)"#) // ui-text: what prompts look like, never shown

private let USER = #"[\p{L}_][\p{L}\p{N}_.-]*@(?:[\p{L}_][\p{L}\p{N}_.-]*|\d+\.\d+\.\d+\.\d+)"#
private let PATH = #"(?:~[^\s/:]*(?:/[^\s:]*)?|(?:\.{1,2}|…)?/[^\s:]*|[A-Za-z]:[\\/]\S*)"# // ui-text: what prompts look like, never shown

/// `user@host:~/folder$ `, with a command after it.
private let AT_PLACE = Pattern(#"^\s*\[?(?:"# + USER + #"(?:[: ]\s*\S+)?|"# + PATH + #")\]?\s*[$%#>]\s+(?=\S)"#)
private let ONLY_USER = Pattern(#"\A(?:"# + USER + #":?)\z"#)
private let ONLY_PATH = Pattern(#"\A(?:"# + PATH + #"/?|~/.*)\z"#)
private let WITH_USER = Pattern("^" + USER + #"(?::\s*|\s+)"#)
private let STARTS_AT_PATH = Pattern("^" + PATH + #"\s+"#)

/// Signs a prompt starts or ends with, and those it says how things are with.
private let SIGNS = "❯➜λ»›⟩$%#>" // ui-text: what prompts look like, never shown
private let STATES = "✗✘✔✓⇡⇣⇕⇅±●○✚✖…" // ui-text: what prompts look like, never shown
private let BEFORE = Pattern(#"^(?:(?:[❯➜»›⟩]\s*)|(?:[λ$%#>](?:\s+|$)))+"#) // ui-text: what prompts look like, never shown
private let AFTER = Pattern(#"(?:\s+["# + SIGNS + STATES + #"]+|[❯➜»⟩])+$"#) // ui-text: what prompts look like, never shown

/// What prompts say about a folder: branch, state, tools, time.
private let GIT = Pattern(#"\A(?:on\s+\S+(?:\s+(?:[\[(]|via|is|took|at).*)?|(?:via|took)\s.*|git:\(.*|\(.*\).*|\[.*\].*|["# + STATES + SIGNS + #"]+)\z"#, .caseInsensitive)

private func trim(_ s: String) -> String { s.trimmingCharacters(in: .whitespacesAndNewlines) }

private func lines(_ s: String) -> [String] {
    s.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n").components(separatedBy: "\n")
}

/// What comes after what was found.
private func after(_ s: String, _ found: NSRange) -> String { (s as NSString).substring(from: NSMaxRange(found)) }

private func dropping(_ s: String, _ prefix: String) -> String { s.hasPrefix(prefix) ? String(s.dropFirst(prefix.count)) : s }

private func trimSlashes(_ s: String) -> String {
    var s = s
    while s.hasSuffix("/") { s.removeLast() }
    return s
}

/// What follows the last slash; all of it where there's none.
private func lastPart(_ s: String) -> String {
    let all = s.unicodeScalars
    guard let at = all.lastIndex(of: "/") else { return s }
    return String(String.UnicodeScalarView(all[all.index(after: at)...]))
}

private func letterOrDigit(_ c: Unicode.Scalar) -> Bool {
    switch c.properties.generalCategory {
    case .uppercaseLetter, .lowercaseLetter, .titlecaseLetter, .modifierLetter, .otherLetter, .decimalNumber: true
    default: false
    }
}

private func readable(_ line: String) -> String {
    trim(SPACES.replace(UNSEEN.replace(GLYPHS.replace(line, " "), " "), " "))
}

private func line(_ raw: String, _ cwd: String?) -> String? {
    let parts = GLYPHS.split(raw).map(readable).filter { !$0.isEmpty }
    let folder = cwd.map { lastPart(trimSlashes($0)) }
    func place(_ s: String) -> Bool { ONLY_PATH.isIn(s) || ONLY_USER.isIn(s) || s == cwd || s == folder }
    if parts.count > 1, POWERLINE.isIn(raw) || place(parts[0]) { return nil }

    var text = FRAME.remove(readable(raw))
    if let found = AT_PLACE.find(text) { text = after(text, found) }
    text = trim(AFTER.remove(BEFORE.remove(text)))
    if ONLY_USER.isIn(text) { return nil }
    // `me@box: vim notes` is about vim.
    if let found = WITH_USER.find(text) { text = trim(after(text, found)) }
    if isPlace(text) { return nil }
    // `~/code on main` or `api git:(main)`: a prompt that lost its signs.
    if let more = afterPlace(text, folder), GIT.isIn(more) { return nil }
    let says = text.unicodeScalars.contains { c in
        letterOrDigit(c) || (c.properties.generalCategory == .otherSymbol && !STATES.unicodeScalars.contains(c))
    }
    return says ? text : nil
}

/// Only a folder or a login, maybe with a prompt's sign after it.
private func isPlace(_ text: String) -> Bool {
    var bare = text
    while let last = bare.unicodeScalars.last, "$%#>]".unicodeScalars.contains(last) { bare.unicodeScalars.removeLast() }
    bare = trim(dropping(bare, "["))
    if ONLY_PATH.isIn(bare) || ONLY_USER.isIn(bare) { return true }
    guard let found = WITH_USER.find(bare) else { return false }
    return bare.utf16.count - found.length <= 64 && !after(bare, found).contains(" ")
}

/// What follows the folder a line starts with.
private func afterPlace(_ text: String, _ folder: String?) -> String? {
    if let found = STARTS_AT_PATH.find(text) { return after(text, found) }
    if let folder, text.utf16.starts(with: (folder + " ").utf16) { return (text as NSString).substring(from: folder.utf16.count + 1) }
    let all = text.unicodeScalars
    guard let space = all.firstIndex(of: " ") else { return nil }
    let rest = String(String.UnicodeScalarView(all[all.index(after: space)...]))
    return rest.hasPrefix("git:(") ? rest : nil
}
