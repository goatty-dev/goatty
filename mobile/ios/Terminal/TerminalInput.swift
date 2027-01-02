import UIKit

// Typing: the phone's keyboard edits a text that `shadow` keeps, and the keys
// of a real one go to the terminal as they are.

extension TerminalView {
    override var canBecomeFirstResponder: Bool { !still && !covered }

    override func becomeFirstResponder() -> Bool {
        let done = super.becomeFirstResponder()
        focusChanged()
        return done
    }

    override func resignFirstResponder() -> Bool {
        let done = super.resignFirstResponder()
        shadow.reset()
        focusChanged()
        return done
    }

    /// Nil is the phone's keyboard. Without it, keys of a real one still arrive.
    override var inputView: UIView? { quiet ? nothing : nil }

    /// Has the keys from now on, and leaves the phone's keyboard as it is.
    func requestFocus() { if !isFirstResponder { _ = becomeFirstResponder() } }

    func showKeyboard() {
        let was = quiet
        quiet = false
        if !isFirstResponder { _ = becomeFirstResponder() } else if was { reloadInputViews() }
    }

    func hideKeyboard() {
        if quiet { return }
        quiet = true
        if isFirstResponder { reloadInputViews() }
    }

    // ---- keys ----

    func press(_ code: KeyCode) {
        let key = KeyInput(code: code, mods: .none, phase: .press, base: nil)
        if press(key) { pane?.key(key: KeyInput(code: code, mods: .none, phase: .release, base: nil)) }
    }

    /// False: it was a shortcut, or there's nobody to get it.
    @discardableResult
    func press(_ key: KeyInput) -> Bool {
        if let action = host?.shortcut(key), host?.onAction(action) == true { return false }
        guard reachable() else { return false }
        forgetTyped()
        typed()
        _ = pane?.key(key: key)
        return true
    }

    /// Only the phone's text system knows what a dead key or a Japanese keyboard makes of it.
    private func isText(_ key: UIKey) -> Bool {
        if !shadow.pending.isEmpty { return true }
        let flags = key.modifierFlags
        guard flags.isDisjoint(with: [.control, .command]), !HardwareKeys.isModifier(key), key.keyCode.rawValue < UIKeyboardHIDUsage.keyboardCapsLock.rawValue else { return false }
        switch key.keyCode {
        case .keyboardReturnOrEnter, .keyboardEscape, .keyboardDeleteOrBackspace, .keyboardTab: return false
        default: break
        }
        if key.characters.isEmpty { return true }
        let language = textInputMode?.primaryLanguage ?? ""
        return ["ja", "zh", "ko", "vi"].contains { language.hasPrefix($0) } && !flags.contains(.alternate)
    }

    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        var rest = Set<UIPress>()
        for p in presses {
            guard let key = p.key else {
                rest.insert(p)
                continue
            }
            HardwareKeys.note(key, down: true)
            if HardwareKeys.isModifier(key) { continue }
            if isText(key) {
                passed.insert(key.keyCode)
                rest.insert(p)
                continue
            }
            guard let input = HardwareKeys.input(key, .press) else {
                rest.insert(p)
                continue
            }
            guard press(input) else { continue }
            held[key.keyCode] = input
            keyRepeat.after(0.4) { [weak self] in self?.again(key.keyCode) }
        }
        if !rest.isEmpty { super.pressesBegan(rest, with: event) }
    }

    /// The phone tells only that a key is down, and not again.
    private func again(_ code: UIKeyboardHIDUsage) {
        guard var key = held[code], hasFocus else { return }
        key.phase = .repeat
        if host?.shortcut(key) == nil, reachable() {
            typed()
            _ = pane?.key(key: key)
        }
        keyRepeat.after(0.033) { [weak self] in self?.again(code) }
    }

    func stopKeys() {
        keyRepeat.cancel()
        held = [:]
    }

    override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        var rest = Set<UIPress>()
        for p in presses {
            guard let key = p.key else {
                rest.insert(p)
                continue
            }
            HardwareKeys.note(key, down: false)
            if passed.remove(key.keyCode) != nil { rest.insert(p) }
            guard var input = held.removeValue(forKey: key.keyCode) else { continue }
            input.phase = .release
            _ = pane?.key(key: input)
            if held.isEmpty { keyRepeat.cancel() }
        }
        if !rest.isEmpty { super.pressesEnded(rest, with: event) }
    }

    override func pressesCancelled(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        for p in presses { if let key = p.key { HardwareKeys.note(key, down: false) } }
        stopKeys()
        super.pressesCancelled(presses, with: event)
    }

    // ---- the phone's own menus and shortcuts ----

    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        switch action {
        case #selector(copy(_:)): list.valid && list.hasSelection
        case #selector(paste(_:)), #selector(selectAll(_:)): source != nil && !still
        // Not in a menu: it's how the app puts the keyboard away, and it passes over who can't.
        case #selector(resignFirstResponder): true
        default: false
        }
    }

    override func copy(_ sender: Any?) { host?.onAction("copy") }
    override func paste(_ sender: Any?) { host?.onAction("paste") }
    override func selectAll(_ sender: Any?) {
        pane?.selectAll()
        invalidate()
        touch.selected()
    }
}

/// A place in the text the keyboard is shown, in UTF-16. That's what `shadow`
/// has, with a space before it: to the left of the cursor there's always
/// something, or the keyboard stops repeating a held Backspace while the
/// shell's line goes on (one from the history, or typed before something else
/// was pressed).
private final class Spot: UITextPosition {
    let at: Int
    init(_ at: Int) { self.at = at }
    override func isEqual(_ object: Any?) -> Bool { (object as? Spot)?.at == at }
    override var hash: Int { at }
}

private final class Span: UITextRange {
    let range: Range<Int>
    init(_ range: Range<Int>) { self.range = range }
    override var start: UITextPosition { Spot(range.lowerBound) }
    override var end: UITextPosition { Spot(range.upperBound) }
    override var isEmpty: Bool { range.isEmpty }
    override func isEqual(_ object: Any?) -> Bool { (object as? Span)?.range == range }
    override var hash: Int { range.hashValue }
}

/// The space before `shadow`'s text.
private let lead = 1

private extension Range<Int> {
    /// From what `shadow` has to what the keyboard is shown, and back.
    var shown: Range<Int> { lowerBound + lead..<upperBound + lead }
    var known: Range<Int> { Swift.max(0, lowerBound - lead)..<Swift.max(0, upperBound - lead) }
}

extension TerminalView: UITextInput {
    // ---- edits ----

    /// Backspace always has something to take away: the shell knows what.
    var hasText: Bool { true }

    func insertText(_ text: String) {
        if text == "\n" || text == "\r" {
            shadow.finishComposing()
            edited()
            return press(.enter)
        }
        if text == "\t" { return press(.tab) }
        shadow.commit(text)
        edited()
    }

    func deleteBackward() {
        guard shadow.length > 0 else { return press(.backspace) }
        shadow.deleteBackward()
        edited()
    }

    func setMarkedText(_ text: String?, selectedRange: NSRange) {
        shadow.compose(text ?? "", cursor: Range(selectedRange))
        edited()
    }

    func unmarkText() {
        shadow.finishComposing()
        edited()
    }

    func replace(_ range: UITextRange, withText text: String) {
        guard let range = (range as? Span)?.range else { return insertText(text) }
        // The space taken away: that's a Backspace further left than what's known.
        if text.isEmpty, range.lowerBound < lead, !range.isEmpty, range.known.isEmpty { return press(.backspace) }
        shadow.replace(range.known, text)
        edited()
    }

    // ---- the text ----

    func text(in range: UITextRange) -> String? { (range as? Span).map { ($0.range.lowerBound < lead && !$0.range.isEmpty ? " " : "") + shadow.part($0.range.known) } }

    var selectedTextRange: UITextRange? {
        get { Span(shadow.selection.shown) }
        set { if let new = newValue as? Span { shadow.select(new.range.known) } }
    }

    var markedTextRange: UITextRange? { shadow.composing.map { Span($0.shown) } }
    var markedTextStyle: [NSAttributedString.Key: Any]? {
        get { nil }
        set {}
    }
    var beginningOfDocument: UITextPosition { Spot(0) }
    var endOfDocument: UITextPosition { Spot(lead + shadow.length) }

    private func at(_ p: UITextPosition) -> Int { (p as? Spot)?.at ?? 0 }

    func textRange(from: UITextPosition, to: UITextPosition) -> UITextRange? { Span(min(at(from), at(to))..<max(at(from), at(to))) }
    func position(from: UITextPosition, offset: Int) -> UITextPosition? {
        let to = at(from) + offset
        return to >= 0 && to <= lead + shadow.length ? Spot(to) : nil
    }
    func position(from: UITextPosition, in direction: UITextLayoutDirection, offset: Int) -> UITextPosition? {
        switch direction {
        case .left, .up: position(from: from, offset: -offset)
        default: position(from: from, offset: offset)
        }
    }
    func compare(_ one: UITextPosition, to other: UITextPosition) -> ComparisonResult { at(one) < at(other) ? .orderedAscending : at(one) > at(other) ? .orderedDescending : .orderedSame }
    func offset(from: UITextPosition, to: UITextPosition) -> Int { at(to) - at(from) }
    func position(within range: UITextRange, farthestIn direction: UITextLayoutDirection) -> UITextPosition? { direction == .left || direction == .up ? range.start : range.end }
    func characterRange(byExtending position: UITextPosition, in direction: UITextLayoutDirection) -> UITextRange? {
        direction == .left || direction == .up ? Span(0..<at(position)) : Span(at(position)..<max(at(position), lead + shadow.length))
    }
    func baseWritingDirection(for position: UITextPosition, in direction: UITextStorageDirection) -> NSWritingDirection { .leftToRight }
    func setBaseWritingDirection(_ writingDirection: NSWritingDirection, for range: UITextRange) {}

    // ---- where it is ----

    /// The keyboard puts its list of candidates there.
    private var caret: CGRect { list.valid && list.caretCol >= 0 ? points(cellRect(list.caretCol, list.caretRow)) : CGRect(x: 0, y: bounds.maxY - 1, width: 1, height: 1) }

    func firstRect(for range: UITextRange) -> CGRect { caret }
    func caretRect(for position: UITextPosition) -> CGRect { CGRect(x: caret.minX, y: caret.minY, width: 2, height: caret.height) }
    func selectionRects(for range: UITextRange) -> [UITextSelectionRect] { [] }
    func closestPosition(to point: CGPoint) -> UITextPosition? { Spot(shadow.selection.shown.upperBound) }
    func closestPosition(to point: CGPoint, within range: UITextRange) -> UITextPosition? { range.end }
    func characterRange(at point: CGPoint) -> UITextRange? { nil }

    // ---- the space bar as a trackpad ----

    func beginFloatingCursor(at point: CGPoint) { floating = (point, 0, 0) }

    func updateFloatingCursor(at point: CGPoint) {
        guard var f = floating, let m = metrics else { return }
        let x = Int((point.x - f.at.x) * density / CGFloat(m.cellWidth))
        // Up and down would leave the line at a prompt, and are what an editor is for.
        let y = pane?.view().fullScreen == true ? Int((point.y - f.at.y) * density / CGFloat(m.cellHeight)) : 0
        for _ in 0..<abs(x - f.x) { press(x < f.x ? .left : .right) }
        for _ in 0..<abs(y - f.y) { press(y < f.y ? .up : .down) }
        (f.x, f.y) = (x, y)
        floating = f
    }

    func endFloatingCursor() { floating = nil }

    // ---- what kind of keyboard ----

    var keyboardType: UIKeyboardType {
        get { .default }
        set {}
    }
    var autocapitalizationType: UITextAutocapitalizationType {
        get { .none }
        set {}
    }
    var autocorrectionType: UITextAutocorrectionType {
        get { options.composing ? .yes : .no }
        set {}
    }
    var spellCheckingType: UITextSpellCheckingType {
        get { options.composing ? .default : .no }
        set {}
    }
    var smartQuotesType: UITextSmartQuotesType {
        get { .no }
        set {}
    }
    var smartDashesType: UITextSmartDashesType {
        get { .no }
        set {}
    }
    var smartInsertDeleteType: UITextSmartInsertDeleteType {
        get { .no }
        set {}
    }
    var inlinePredictionType: UITextInlinePredictionType {
        get { .no }
        set {}
    }
    var keyboardAppearance: UIKeyboardAppearance {
        get { .default }
        set {}
    }
    var returnKeyType: UIReturnKeyType {
        get { .default }
        set {}
    }
}
