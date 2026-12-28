import Foundation

/// What the keyboard believes the text field holds, and what of it the
/// terminal got. Keyboards edit that text in all kinds of ways (they replace
/// a word, or take a letter back to put another in); a terminal only knows
/// typing and Backspace. After every edit, `flush` tells the difference.
/// All positions are in UTF-16, as the keyboard's are.
final class ImeShadow {
    /// Takes back so many characters, then types the text.
    private let send: (Int, String) -> Void
    /// The cursor moved by so many characters.
    private let move: (Int) -> Void

    private var text: [UInt16] = []
    private var sent: [UInt16] = []
    private var extraDeletes = 0
    private static let limit = 2000

    private(set) var selection = 0..<0

    /// What's being composed: shown at the cursor, and sent once it's finished.
    private(set) var composing: Range<Int>?

    init(send: @escaping (Int, String) -> Void, move: @escaping (Int) -> Void = { _ in }) {
        self.send = send
        self.move = move
    }

    var length: Int { text.count }
    var all: String { string(text) }

    /// What's composed and not sent yet.
    var pending: String { composing.map(part) ?? "" }

    /// The cursor inside `pending`.
    var pendingCursor: Int { composing.map { min(max(selection.upperBound - $0.lowerBound, 0), $0.count) } ?? 0 }

    func part(_ r: Range<Int>) -> String { string(text[r.clamped(to: 0..<text.count)]) }
    private func string(_ s: some Collection<UInt16>) -> String { String(decoding: s, as: UTF16.self) }

    /// Something else was typed, or the program changed: start afresh.
    func reset() {
        text = []
        sent = []
        extraDeletes = 0
        selection = 0..<0
        composing = nil
    }

    /// Finished text at the cursor, instead of what's being composed.
    func commit(_ s: String) {
        replace(s)
        composing = nil
    }

    /// `cursor`: inside of it.
    func compose(_ s: String, cursor: Range<Int>? = nil) {
        let start = replace(s)
        let end = start + s.utf16.count
        composing = s.isEmpty ? nil : start..<end
        if let cursor { selection = (start + cursor.lowerBound..<start + cursor.upperBound).clamped(to: start..<end) }
    }

    func finishComposing() { composing = nil }

    @discardableResult
    private func replace(_ s: String) -> Int {
        let old = composing ?? selection
        let new = Array(s.utf16)
        text.replaceSubrange(old, with: new)
        selection = old.lowerBound + new.count..<old.lowerBound + new.count
        return old.lowerBound
    }

    func replace(_ range: Range<Int>, _ s: String) {
        composing = nil
        selection = range.clamped(to: 0..<text.count)
        commit(s)
    }

    /// Deletes what's selected, or the character before the cursor.
    func deleteBackward() {
        if !selection.isEmpty { return commit("") }
        let at = selection.lowerBound
        guard at > 0 else {
            // The keyboard forgot what it wrote, but the shell's line goes on.
            extraDeletes += 1
            return
        }
        let start = (all as NSString).rangeOfComposedCharacterSequence(at: at - 1).location
        text.removeSubrange(start..<at)
        if let c = composing {
            let shift = { (i: Int) in i <= start ? i : max(start, i - (at - start)) }
            let left = shift(c.lowerBound)..<shift(c.upperBound)
            composing = left.isEmpty ? nil : left
        }
        selection = start..<start
    }

    /// Never half of a surrogate pair.
    private func whole(_ i: Int) -> Int { i > 0 && i < text.count && UTF16.isTrailSurrogate(text[i]) && UTF16.isLeadSurrogate(text[i - 1]) ? i - 1 : i }

    private func points(_ s: some Collection<UInt16>) -> Int { string(s).unicodeScalars.count }

    /// The keyboard moved the cursor. Does nothing if it only confirmed where it is.
    func select(_ range: Range<Int>) {
        let to = range.clamped(to: 0..<text.count)
        if to == selection { return }
        guard to.isEmpty, composing == nil else {
            selection = to
            return
        }
        flush()
        let (at, was) = (to.lowerBound, selection.upperBound)
        move(at >= was ? points(text[was..<at]) : -points(text[at..<was]))
        // From here on the text on both sides is the shell's business.
        reset()
    }

    /// Send what changed since the last time.
    func flush() {
        let extra = extraDeletes
        extraDeletes = 0
        var target = text
        if let composing { target.removeSubrange(composing) }
        if target == sent, extra == 0 { return }
        var same = zip(target, sent).prefix { $0 == $1 }.count
        if same > 0, same < max(target.count, sent.count), UTF16.isLeadSurrogate(target[same - 1]) { same -= 1 }
        let gone = points(sent[same...])
        let fresh = string(target[same...])
        sent = target
        // What was deleted beyond the known text comes before all of it.
        if gone + extra > 0 || !fresh.isEmpty { send(gone + extra, fresh) }
        if fresh.contains(where: { $0.isNewline || $0 == "\t" }) {
            let open = pending
            reset()
            if !open.isEmpty { compose(open) }
        } else if text.count > Self.limit, composing == nil {
            let cut = whole(text.count - Self.limit / 2)
            text.removeSubrange(..<cut)
            sent = text
            selection = max(0, selection.lowerBound - cut)..<max(0, selection.upperBound - cut)
        }
    }
}
