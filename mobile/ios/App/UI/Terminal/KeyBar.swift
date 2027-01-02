import SwiftUI

/// App actions with an icon, and the label that stands for it.
private let icons: [String: (String, Icon)] = [
    "paste": ("Paste", .clipboardPaste),
    "copy": ("Copy", .copy),
    "toggle_keyboard": ("Keyboard", .keyboard),
    "snippets": ("Snippets", .braces),
    "save_command_line": ("Save command", .bookmarkPlus),
    "reload_shells": ("Reload shells", .refresh),
    "composer": ("Compose", .pencil),
    "find": ("Find", .search),
    "view_last_output": ("Output", .fileText),
    "copy_last_output": ("Copy output", .copy),
    "previous_prompt": ("Prev", .chevronUp),
    "next_prompt": ("Next", .chevronDown),
    "scroll_to_bottom": ("Bottom", .arrowDown),
    "clear_screen": ("Clear", .eraser),
    "context_menu": ("Menu", .ellipsis),
    "list_sessions": ("Sessions", .list),
]

extension BarKey {
    func icon() -> Icon? {
        guard case .app(let action) = action, let (name, icon) = icons[action] else { return nil }
        return label.isEmpty || label == name ? icon : nil
    }

    /// What VoiceOver calls the key.
    func spoken() -> String {
        switch action {
        case .arrows: "Arrow keys"
        case .app(let action): icons[action]?.0 ?? (label.isEmpty ? action.replacingOccurrences(of: "_", with: " ") : label)
        case .key(let key):
            key.replacingOccurrences(of: "ctrl-", with: "Control ").replacingOccurrences(of: "shift-", with: "Shift ").replacingOccurrences(of: "alt-", with: "Alt ")
        case .modifier(let m): m.name
        case .text(let text): label.isEmpty ? text : label
        }
    }

    fileprivate var width: CGFloat { action == .arrows ? 92 : icon() != nil ? 46 : max(44, CGFloat(label.count) * 9 + 18) }
}

extension Modifier {
    fileprivate var name: String {
        switch self {
        case .ctrl: "Ctrl"
        case .alt: "Alt"
        case .shift: "Shift"
        case .logo: "Logo"
        }
    }
}

private struct BarCalls {
    var key: (KeyAction, Bool) -> Void
    var modifier: (Modifier, Bool, Bool) -> Void
}

struct KeyBar: View {
    let layout: KeyLayout
    let program: ProgramRow?
    let modifiers: ModifierStates
    let settings: Settings
    /// App actions that are on, until their key is pressed again.
    let on: Set<String>
    /// The action, and whether it repeats itself.
    let onKey: (KeyAction, Bool) -> Void
    /// Down or up, and whether that was no press after all.
    let onModifier: (Modifier, Bool, Bool) -> Void
    @State private var more: Bool
    @State private var variants: Variants?
    @Environment(\.window) private var window

    /// What a key held down offers.
    fileprivate struct Variants: Equatable {
        let of: BarKey
        /// The key, in the window.
        let at: CGRect
        var hovered = -1

        /// Of each of them: enough for the longest.
        var each: CGFloat { max(52, CGFloat(of.variants.map(\.label.count).max() ?? 0) * 8.5 + 18) }

        func left(_ window: CGFloat) -> CGFloat {
            let wide = CGFloat(of.variants.count) * each
            return max(4, min(at.midX - wide / 2, window - wide - 4))
        }

        /// The one under a point in the window; -1: outside.
        func cell(_ x: CGFloat, _ window: CGFloat) -> Int {
            let i = Int(((x - left(window)) / each).rounded(.down))
            return of.variants.indices.contains(i) ? i : -1
        }
    }

    init(
        layout: KeyLayout, program: ProgramRow?, modifiers: ModifierStates, settings: Settings, on: Set<String> = [],
        onKey: @escaping (KeyAction, Bool) -> Void, onModifier: @escaping (Modifier, Bool, Bool) -> Void, startOpen: Bool = false
    ) {
        self.layout = layout
        self.program = program
        self.modifiers = modifiers
        self.settings = settings
        self.on = on
        self.onKey = onKey
        self.onModifier = onModifier
        _more = State(initialValue: startOpen)
    }

    /// A row stays the same one when others come above it, or it would glide up to become one of them.
    private struct Row: Identifiable {
        let id: String
        let keys: [BarKey]
    }

    private var rows: [Row] {
        func rows(_ of: String, _ all: [[BarKey]]) -> [Row] { all.indices.map { Row(id: "\(of) \($0)", keys: all[$0]) } }
        let all = rows("program", program.map { [$0.keys] } ?? []) + rows("more", more ? layout.more.map(\.keys) : []) + rows("always", layout.rows.map(\.keys))
        return all.filter { !$0.keys.isEmpty }
    }

    var body: some View {
        let hasMore = layout.more.contains { !$0.keys.isEmpty }
        let rows = rows
        VStack(spacing: 0) {
            ForEach(rows) { row in
                HStack(spacing: 0) {
                    keys(row.keys, hasMore)
                    if hasMore, row.id == rows.last?.id {
                        Button {
                            variants = nil
                            withAnimation(.easeOut(duration: 0.15)) { more.toggle() }
                        } label: {
                            Glyph(more ? .chevronDown : .chevronUp, size: 16).frame(width: 34).frame(maxHeight: .infinity).contentShape(.rect)
                        }
                        .buttonStyle(.plain).accessibilityLabel(more ? "Fewer keys" : "More keys")
                    }
                }
                .frame(height: CGFloat(settings.keyHeight)).transition(.opacity)
            }
        }
        .padding(.vertical, 3).background(goatty.sidebar.c)
        .overlay(alignment: .topLeading) { if let v = variants { GeometryReader { g in popup(v, g.frame(in: .global)) } } }
        .task(id: variants) {
            // Left open to be tapped, but not forever.
            guard variants != nil else { return }
            try? await Task.sleep(for: .seconds(6))
            if !Task.isCancelled { variants = nil }
        }
    }

    private func keys(_ keys: [BarKey], _ hasMore: Bool) -> some View {
        let calls = BarCalls(key: { action, again in
            variants = nil
            onKey(action, again)
        }, modifier: onModifier)
        return GeometryReader { g in
            let all = keys.reduce(0) { $0 + $1.width }
            let fits = all <= g.size.width
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 0) {
                    ForEach(keys.indices, id: \.self) { i in
                        let key = keys[i]
                        let width = fits ? key.width / all * g.size.width : key.width
                        Group {
                            if key.action == .arrows { Stick(settings: settings, calls: calls) } else {
                                Key(key: key, held: held(key), on: isOn(key), settings: settings, window: window.width, calls: calls, variants: $variants) { up in
                                    variants = nil
                                    if hasMore || !up { withAnimation(.easeOut(duration: 0.15)) { more = up } }
                                }
                            }
                        }
                        .padding(2).frame(width: width, height: g.size.height)
                    }
                }
            }
            .scrollDisabled(fits)
        }
    }

    private func isOn(_ key: BarKey) -> Bool { if case .app(let action) = key.action { on.contains(action) } else { false } }

    private func held(_ key: BarKey) -> ModifierState {
        guard case .modifier(let m) = key.action else { return .off }
        switch m {
        case .ctrl: return modifiers.ctrl
        case .alt: return modifiers.alt
        case .shift: return modifiers.shift
        case .logo: return modifiers.logo
        }
    }

    /// Above their key and inside the window.
    private func popup(_ v: Variants, _ bar: CGRect) -> some View {
        HStack(spacing: 0) {
            ForEach(v.of.variants.indices, id: \.self) { i in
                let on = i == v.hovered
                Text(v.of.variants[i].label).style(.labelLarge, on ? goatty.onAccent.c : goatty.text.c).lineLimit(1)
                    .frame(width: v.each, height: 50).background(on ? goatty.accent.c : .clear).contentShape(.rect)
                    .onTapGesture {
                        variants = nil
                        onKey(v.of.variants[i].action, false)
                    }
            }
        }
        .background(goatty.popover.c).clipShape(.round(Round.medium)).shadow(color: .black.opacity(0.35), radius: 8, y: 3)
        .offset(x: v.left(window.width) - bar.minX, y: v.at.minY - bar.minY - 56)
    }
}

// ---- fingers ----

/// Where a finger is on a key. Keys need more than a tap: they are held,
/// repeat, and share the finger with the row that scrolls.
private struct Fingers: UIViewRepresentable {
    var down: (CGPoint, Board) -> Void
    var move: (CGPoint) -> Void = { _ in }
    var up: () -> Void
    var cancel: () -> Void

    func makeUIView(context: Context) -> Board { Board() }
    func updateUIView(_ view: Board, context: Context) { view.calls = self }

    final class Board: UIView {
        var calls: Fingers?

        /// The row stays where it is, and nobody else gets the finger.
        var holds = false {
            didSet {
                guard holds != oldValue else { return }
                var above = superview
                while let v = above, !(v is UIScrollView) { above = v.superview }
                (above as? UIScrollView)?.panGestureRecognizer.isEnabled = !holds
            }
        }

        override init(frame: CGRect) {
            super.init(frame: frame)
            backgroundColor = .clear
            isAccessibilityElement = false
        }
        required init?(coder: NSCoder) { fatalError() }

        override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) { if let t = touches.first { calls?.down(t.location(in: self), self) } }
        override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) { if let t = touches.first { calls?.move(t.location(in: self)) } }
        override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
            calls?.up()
            holds = false
        }
        override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
            calls?.cancel()
            holds = false
        }
    }
}

@MainActor
private enum Haptic {
    private static let light = UIImpactFeedbackGenerator(style: .light)
    private static let medium = UIImpactFeedbackGenerator(style: .medium)
    private static let small = UISelectionFeedbackGenerator()
    static func tap(_ s: Settings) { if s.haptics { light.impactOccurred() } }
    static func long(_ s: Settings) { if s.haptics { medium.impactOccurred() } }
    static func tick(_ s: Settings) { if s.haptics { small.selectionChanged() } }
}

/// A finger that goes on to scroll has left its place by then.
private let SETTLE = 0.09
private let FLASH = 0.07
private let LONG = 0.4

private struct Key: View {
    let key: BarKey
    let held: ModifierState
    let on: Bool
    let settings: Settings
    let window: CGFloat
    let calls: BarCalls
    @Binding var variants: KeyBar.Variants?
    /// The finger went up or down: more rows, or fewer.
    let pull: (Bool) -> Void

    @State private var pressed = false
    @State private var at = CGRect.zero
    @State private var press = Press()

    @MainActor private final class Press {
        enum Doing { case nothing, waiting, down, held, choosing }
        var doing = Doing.nothing
        var from = CGPoint.zero
        weak var board: Fingers.Board?
        let settle = Later()
        let long = Later()
        let again = Later()
    }

    private var modifier: Modifier? { if case .modifier(let m) = key.action { m } else { nil } }

    var body: some View {
        let color = held == .locked ? goatty.onAccent.c : on ? goatty.accentText.c : goatty.text.c
        let back = held == .locked ? goatty.accent.c : held == .once || on ? goatty.accentSoft.c : pressed ? goatty.controlHover.c : goatty.control.c
        ZStack {
            RoundedRectangle(cornerRadius: Round.small, style: .continuous).fill(back)
            if held == .once { RoundedRectangle(cornerRadius: Round.small, style: .continuous).strokeBorder(goatty.accent.c, lineWidth: 1) }
            if let icon = key.icon() { Glyph(icon, size: 19, tint: color) } else {
                Text(key.label).font(.custom("Inter-Medium", fixedSize: 14)).foregroundStyle(color).lineLimit(1).fixedSize()
            }
        }
        .overlay(alignment: .topTrailing) { if !key.variants.isEmpty { Circle().fill(goatty.faint.c).frame(width: 3, height: 3).padding(4) } }
        .overlay { Fingers(down: down, move: move, up: up, cancel: cancel) }
        .background { GeometryReader { g in Color.clear.onAppear { at = g.frame(in: .global) }.onChange(of: g.frame(in: .global)) { at = g.frame(in: .global) } } }
        .hoverEffect(.highlight)
        .accessibilityElement(children: .ignore).accessibilityLabel(key.spoken()).accessibilityAddTraits(on ? [.isButton, .isSelected] : .isButton)
        .accessibilityValue(modifier == nil ? "" : held == .off ? "Off" : held == .once ? "For the next key" : "Locked")
        .accessibilityAction {
            if let modifier {
                calls.modifier(modifier, true, false)
                calls.modifier(modifier, false, false)
            } else { calls.key(key.action, false) }
        }
        .accessibilityActions { ForEach(key.variants.indices, id: \.self) { i in Button(key.variants[i].label) { calls.key(key.variants[i].action, false) } } }
        .onDisappear { if press.doing != .nothing { cancel() } }
    }

    private func down(_ point: CGPoint, _ board: Fingers.Board) {
        press.doing = .waiting
        press.from = point
        press.board = board
        // Nothing shows or buzzes until it's clear that this isn't scrolling.
        press.settle.after(SETTLE) { begin() }
        press.long.after(LONG) { hold() }
    }

    private func begin() {
        guard press.doing == .waiting else { return }
        press.doing = .down
        pressed = true
        if let modifier { calls.modifier(modifier, true, false) }
    }

    private func move(_ point: CGPoint) {
        let (dx, dy) = (point.x - press.from.x, point.y - press.from.y)
        switch press.doing {
        case .waiting, .down:
            if abs(dy) > 20, abs(dy) > abs(dx) * 1.5 {
                cancel()
                pull(dy < 0)
            } else if !CGRect(origin: .zero, size: at.size).insetBy(dx: -8, dy: -20).contains(point) { cancel() }
        case .choosing:
            guard hypot(dx, dy) > 9, var v = variants else { return }
            let now = v.cell(at.minX + point.x, window)
            if now != v.hovered { Haptic.tick(settings) }
            v.hovered = now
            variants = v
        default: break
        }
    }

    /// The finger stayed.
    private func hold() {
        guard press.doing == .down else { return }
        press.board?.holds = true
        if modifier != nil {
            // Held like on a real keyboard, for keys pressed meanwhile.
            Haptic.long(settings)
            press.doing = .held
        } else if !key.variants.isEmpty {
            Haptic.long(settings)
            press.doing = .choosing
            variants = KeyBar.Variants(of: key, at: at)
        } else if case .key = key.action {
            Haptic.tap(settings)
            press.doing = .held
            calls.key(key.action, false)
            again()
        }
    }

    private func again() {
        press.again.after(Double(min(max(settings.keyRepeatMs, 15), 500)) / 1000) {
            guard press.doing == .held else { return }
            calls.key(key.action, true)
            again()
        }
    }

    private func up() {
        // A quick tap was too short for anything to show.
        if press.doing == .waiting { begin() }
        switch press.doing {
        case .down:
            Haptic.tap(settings)
            if let modifier { calls.modifier(modifier, false, false) } else { calls.key(key.action, false) }
        case .held: if let modifier { calls.modifier(modifier, false, false) }
        case .choosing:
            if let v = variants, v.of.variants.indices.contains(v.hovered) { calls.key(v.of.variants[v.hovered].action, false) }
        default: break
        }
        over()
        DispatchQueue.main.asyncAfter(deadline: .now() + FLASH) { if press.doing == .nothing { pressed = false } }
    }

    private func cancel() {
        if let modifier, press.doing == .down || press.doing == .held { calls.modifier(modifier, false, true) }
        over()
        pressed = false
    }

    private func over() {
        press.settle.cancel()
        press.long.cancel()
        press.again.cancel()
        press.board?.holds = false
        press.doing = .nothing
    }
}

// ---- the arrows ----

private enum Way: String, CaseIterable {
    case up, down, left, right

    init(_ x: CGFloat, _ y: CGFloat) { self = abs(x) > abs(y) ? (x < 0 ? .left : .right) : y < 0 ? .up : .down }
}

/// All four arrows in one key: tap a side for one step, or put the finger down
/// and pull. The further, the faster it repeats.
private struct Stick: View {
    let settings: Settings
    let calls: BarCalls
    @State private var pulled = CGSize.zero
    @State private var active: Way?
    @State private var hold = Hold()

    @MainActor private final class Hold {
        var from = CGPoint.zero
        var side = Way.right
        var began = 0.0
        var sent = false
        let again = Later()
    }

    private static let dead: CGFloat = 10
    private static let far: CGFloat = 70

    var body: some View {
        let d = max(1, hypot(pulled.width, pulled.height))
        let s = min(1, 9 / d)
        ZStack {
            RoundedRectangle(cornerRadius: Round.small, style: .continuous).fill(active != nil ? goatty.controlHover.c : goatty.control.c)
            Glyph(.chevronLeft, size: 14, tint: tone(.left)).padding(.leading, 5).frame(maxWidth: .infinity, alignment: .leading)
            Glyph(.chevronRight, size: 14, tint: tone(.right)).padding(.trailing, 5).frame(maxWidth: .infinity, alignment: .trailing)
            Glyph(.chevronUp, size: 13, tint: tone(.up)).frame(maxHeight: .infinity, alignment: .top)
            Glyph(.chevronDown, size: 13, tint: tone(.down)).frame(maxHeight: .infinity, alignment: .bottom)
            Circle().fill(active != nil ? goatty.accent.c : goatty.muted.c).frame(width: 12, height: 12).offset(x: pulled.width * s, y: pulled.height * s)
        }
        .overlay { Fingers(down: down, move: move, up: { up(true) }, cancel: { up(false) }) }
        .hoverEffect(.highlight)
        .accessibilityElement(children: .ignore).accessibilityLabel("Arrow keys").accessibilityAddTraits(.isButton)
        .accessibilityActions { ForEach(Way.allCases, id: \.self) { w in Button(w.rawValue.capitalized) { calls.key(.key(key: w.rawValue), false) } } }
        .onDisappear { up(false) }
    }

    private func tone(_ w: Way) -> Color { active == w ? goatty.accent.c : goatty.muted.c }

    private func fire(_ w: Way, _ again: Bool) {
        if again { Haptic.tick(settings) } else { Haptic.tap(settings) }
        calls.key(.key(key: w.rawValue), again)
        hold.sent = true
    }

    private func down(_ point: CGPoint, _ board: Fingers.Board) {
        // The row must not scroll with it.
        board.holds = true
        hold.from = point
        hold.sent = false
        hold.began = CACurrentMediaTime()
        hold.side = Way((point.x - board.bounds.midX) / max(1, board.bounds.width), (point.y - board.bounds.midY) / max(1, board.bounds.height))
        again()
    }

    private func again() {
        let d = hypot(pulled.width, pulled.height)
        let wait = active == nil ? 30 : d <= Self.dead ? 90 : 170 - 130 * min(max((d - Self.dead) / (Self.far - Self.dead), 0), 1)
        hold.again.after(wait / 1000) {
            if let active { fire(active, true) } else if CACurrentMediaTime() - hold.began > LONG {
                // Held on one side without pulling.
                active = hold.side
                fire(hold.side, false)
            }
            again()
        }
    }

    private func move(_ point: CGPoint) {
        pulled = CGSize(width: point.x - hold.from.x, height: point.y - hold.from.y)
        guard hypot(pulled.width, pulled.height) > Self.dead else { return }
        let w = Way(pulled.width, pulled.height)
        if w != active {
            active = w
            fire(w, false)
            again()
        }
    }

    private func up(_ tapped: Bool) {
        hold.again.cancel()
        if tapped, !hold.sent { fire(hold.side, false) }
        pulled = .zero
        active = nil
    }
}
