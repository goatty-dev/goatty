import UIKit

/// The terminal for VoiceOver: an element per line on screen, and new output
/// read out in batches rather than character by character.
@MainActor
final class RowAccess {
    private unowned let view: TerminalView
    private var lines: [String] = []
    private var spoken: [String] = []
    private var elements: [Int: Line] = [:]
    private let batch = Later()
    private var waiting = false

    init(_ view: TerminalView) { self.view = view }

    private final class Line: UIAccessibilityElement {
        let row: Int
        init(_ view: TerminalView, _ row: Int) {
            self.row = row
            super.init(accessibilityContainer: view)
            accessibilityTraits = .staticText
        }
        private var view: TerminalView? { accessibilityContainer as? TerminalView }
        override var accessibilityFrameInContainerSpace: CGRect {
            get {
                guard let view else { return .zero }
                var r = view.points(view.cellRect(0, row))
                r.size.width = view.bounds.width - r.minX
                return r
            }
            set {}
        }
        override func accessibilityActivate() -> Bool {
            view?.host?.onTap()
            return view != nil
        }
    }

    func reset() {
        lines = []
        spoken = []
        elements = [:]
    }

    func stop() {
        batch.cancel()
        waiting = false
    }

    /// The screen may have changed.
    func changed() {
        guard UIAccessibility.isVoiceOverRunning, !waiting, !view.still else { return }
        waiting = true
        batch.after(0.7) { [weak self] in self?.announce() }
    }

    private func announce() {
        waiting = false
        lines = view.pane?.screenText() ?? []
        let fresh = Self.newLines(spoken, lines)
        spoken = lines
        UIAccessibility.post(notification: .layoutChanged, argument: nil)
        if !fresh.isEmpty, view.hasFocus { UIAccessibility.post(notification: .announcement, argument: fresh.suffix(12).joined(separator: "\n")) }
    }

    func all() -> [Any] {
        lines = view.pane?.screenText() ?? []
        return lines.indices.compactMap { i in
            guard lines[i].contains(where: { !$0.isWhitespace }) else { return nil }
            let e = elements[i] ?? Line(view, i)
            elements[i] = e
            e.accessibilityLabel = lines[i]
            return e
        }
    }

    /// Lines of `now` that weren't on screen `before`, scrolling aside.
    nonisolated static func newLines(_ before: [String], _ now: [String]) -> [String] {
        var known = Dictionary(before.map { ($0, 1) }, uniquingKeysWith: +)
        return now.filter { line in
            let n = known[line, default: 0]
            if n > 0 { known[line] = n - 1 }
            return n == 0 && line.contains { !$0.isWhitespace }
        }
    }
}

extension TerminalView {
    /// Its lines are, one by one. As a text field it would hide them.
    override var isAccessibilityElement: Bool {
        get { false }
        set {}
    }

    override var accessibilityElements: [Any]? {
        get { still ? nil : access.all() }
        set {}
    }

    override var accessibilityLabel: String? {
        get { "Terminal" }
        set {}
    }

    override func accessibilityScroll(_ direction: UIAccessibilityScrollDirection) -> Bool {
        let page = Int32(max(1, rows - 1))
        switch direction {
        case .down, .previous: _ = pane?.scrollHistory(lines: page)
        case .up, .next: _ = pane?.scrollHistory(lines: -page)
        default: return false
        }
        invalidate()
        UIAccessibility.post(notification: .pageScrolled, argument: nil)
        return true
    }
}
