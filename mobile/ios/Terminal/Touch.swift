import UIKit

/// Fingers, a mouse and a trackpad on a `TerminalView`. In the view's pixels.
@MainActor
final class Touch: NSObject {
    private enum Doing { case nothing, waiting, scrolling, swiping, panning, selecting, handle, two, pinching, history, ignoring, mouseSelect, mouseProgram }

    private enum End: CaseIterable { case start, end }

    /// A finger, or the pointer.
    private struct Spot {
        var x: CGFloat = 0
        var y: CGFloat = 0
        /// In the window: the view itself moves with a swipe.
        var out = CGPoint.zero
        var time: TimeInterval = 0
    }

    private unowned let view: TerminalView
    private var density: CGFloat { view.density }
    private var slop: CGFloat { 9 * density }
    private var near: CGFloat { 40 * density }
    private static let longPress = 0.42
    private static let doubleTap = 0.3
    private static let edgeStep = 0.045
    private var pane: Pane? { view.pane }
    private var options: TerminalOptions { view.options }

    private var doing = Doing.nothing
    private var down = Spot()
    private var last = Spot()
    private var trail: [Spot] = []

    /// The program in front reacts to drags itself.
    private var programScrolls = false
    private var programLines: CGFloat = 0

    /// What the pane was doing when the finger went down.
    private var usesMouse = false

    init(_ view: TerminalView) { self.view = view }

    private let impact = UIImpactFeedbackGenerator(style: .medium)
    private let tick = UISelectionFeedbackGenerator()
    private func thump() { if options.haptics { impact.impactOccurred() } }
    private func click() { if options.haptics { tick.selectionChanged() } }

    /// Something `PaneView` tells may have changed.
    func paneChanged() {
        guard let v = pane?.view() else { return }
        usesMouse = v.usesMouse
        programScrolls = v.fullScreen || (v.usesMouse && options.touchProgram)
    }

    func cancel() {
        press.cancel()
        linkTap.cancel()
        edge.cancel()
        stopFling()
        endLoupe()
        settleSwipe()
        fingers = []
        doing = .nothing
        closeMenu()
        settle()
    }

    // ---- fingers ----

    private var fingers: [UITouch] = []

    private func spot(_ t: UITouch) -> Spot {
        let at = t.location(in: view)
        return Spot(x: at.x * density, y: at.y * density, out: t.location(in: nil), time: t.timestamp)
    }

    func began(_ touches: Set<UITouch>, _ event: UIEvent?) {
        guard pane != nil else { return }
        for t in touches.sorted(by: { $0.timestamp < $1.timestamp }) {
            if t.type == .indirectPointer {
                mouseDown(spot(t), event)
                continue
            }
            fingers.append(t)
            if fingers.count == 1 { fingerDown(spot(t)) } else { secondDown() }
        }
    }

    func moved(_ touches: Set<UITouch>, _ event: UIEvent?) {
        if let t = touches.first(where: { $0.type == .indirectPointer }) { return mouseMoved(spot(t), event) }
        guard let first = fingers.first else { return }
        let s = spot(first)
        follow(s)
        move(s)
    }

    func ended(_ touches: Set<UITouch>, _ event: UIEvent?) {
        for t in touches {
            if t.type == .indirectPointer {
                mouseUp(spot(t), event)
                continue
            }
            guard let i = fingers.firstIndex(of: t) else { continue }
            if fingers.count > 1 { secondUp(i) } else { up(spot(t)) }
            if let i = fingers.firstIndex(of: t) { fingers.remove(at: i) }
        }
    }

    func cancelled() {
        endSelecting()
        cancel()
    }

    private func follow(_ s: Spot) {
        trail.append(s)
        trail.removeAll { s.time - $0.time > 0.1 }
    }

    /// Of the finger on the screen, in points per second.
    private func velocity(_ now: TimeInterval) -> CGPoint {
        guard let a = trail.first, let b = trail.last, b.time > a.time, now - b.time < 0.05 else { return .zero }
        let t = b.time - a.time
        return CGPoint(x: (b.out.x - a.out.x) / t, y: (b.out.y - a.out.y) / t)
    }

    private func fingerDown(_ s: Spot) {
        let rolling = speed != 0
        stopFling()
        trail = [s]
        down = s
        last = s
        byTouch = true
        view.host?.onTouched()
        paneChanged()
        programLines = 0
        if let h = handleAt(s.x, s.y) { return grab(h, s) }
        // Touching rolling text only stops it.
        doing = rolling ? .ignoring : .waiting
        if !rolling { press.after(Self.longPress) { [weak self] in self?.heldLong() } }
    }

    private func move(_ s: Spot) {
        let (dx, dy) = (s.x - last.x, s.y - last.y)
        switch doing {
        case .waiting, .ignoring:
            if hypot(s.x - down.x, s.y - down.y) > slop {
                press.cancel()
                begin(s)
            }
        case .scrolling: scroll(dy, s)
        case .history, .two, .pinching: two()
        case .swiping: view.host?.onSwipe(s.out.x - swipeFrom)
        case .panning:
            view.pan(dx)
            if dy != 0 { if view.watching { view.dragPixels(dy) } else { scroll(dy, s) } }
        case .selecting, .handle: dragSelection(s.x, s.y)
        default: break
        }
        last = s
    }

    private func begin(_ s: Spot) {
        let sideways = abs(s.x - down.x) > abs(s.y - down.y) * 1.5
        if view.pans, !sideways || view.canPan(s.x - down.x) {
            doing = .panning
        } else if sideways, options.swipe, !(usesMouse && options.touchProgram) {
            swipeFrom = s.out.x
            doing = .swiping
        } else {
            doing = .scrolling
        }
        // The slop isn't part of the movement, or the text would jump.
        last = s
    }

    /// The finger moves text of goatty's own history.
    var movesText: Bool { doing == .scrolling || doing == .history || doing == .panning }

    /// False when there's nothing more that way. `s`: the finger; nil: a fling.
    @discardableResult
    private func scroll(_ dy: CGFloat, _ s: Spot?) -> Bool {
        if !programScrolls {
            if s == nil { return view.scrollPixels(dy) }
            view.dragPixels(dy)
            return true
        }
        guard let h = view.metrics?.cellHeight else { return false }
        programLines += dy / CGFloat(h)
        let lines = Int(programLines)
        if lines == 0 { return true }
        programLines -= CGFloat(lines)
        let at = view.clamped(view.cellAt(s?.x ?? down.x, s?.y ?? down.y))
        // It has a screen of its own but leaves scrolling to goatty: like any other text from here on.
        if case .history = pane?.scrollAt(lines: Int32(lines), at: at, mods: .none) { programScrolls = false }
        view.invalidate()
        return true
    }

    private func up(_ s: Spot) {
        press.cancel()
        switch doing {
        case .waiting: tap(s)
        case .scrolling, .panning: release(velocity(s.time).y * density)
        case .swiping: view.host?.onSwiped(velocity(s.time).x)
        case .selecting, .handle: endSelecting()
        default: settle()
        }
        doing = .nothing
    }

    // ---- rolling on ----

    /// Pixels per second; 0: it doesn't.
    private var speed: CGFloat = 0
    private var rolledAt: TimeInterval = 0
    /// How fast it gets slower, like everything else that scrolls on the phone.
    private static let drag = CGFloat(-1000 * log(0.998))

    private func release(_ v: CGFloat) {
        view.spring()
        guard abs(v) > 60 * density else { return settle() }
        speed = min(max(v, -8000 * density), 8000 * density)
        rolledAt = CACurrentMediaTime()
        view.invalidate()
    }

    /// Before each frame.
    func fling() {
        roll()
        rest()
    }

    private func roll() {
        guard speed != 0 else { return }
        let now = CACurrentMediaTime()
        let t = CGFloat(min(now - rolledAt, 0.1))
        rolledAt = now
        let slower = speed * exp(-Self.drag * t)
        let dy = (speed - slower) / Self.drag
        speed = slower
        // Older lines that are on their way may still come: it waits for them without moving anything.
        if scroll(dy, nil) || (dy > 0 && view.awaitsOlder) {
            if abs(speed) < 25 * density {
                stopFling()
                settle()
            }
            view.invalidate()
        } else {
            let v = speed
            stopFling()
            view.align()
            view.spring(v)
        }
    }

    func stopFling() {
        speed = 0
        settling = nil
    }

    private var settling: (from: TimeInterval, way: CGFloat, done: CGFloat)?

    /// Come to rest: back from past an end, and on whole lines.
    private func settle() {
        view.spring()
        let way = view.toLine()
        if abs(way) < 0.5 || programScrolls { return }
        settling = (CACurrentMediaTime(), way, 0)
        view.invalidate()
    }

    private func rest() {
        guard var s = settling else { return }
        let part = min(1, CGFloat(CACurrentMediaTime() - s.from) / 0.11)
        let at = s.way * (1 - (1 - part) * (1 - part))
        view.scrollPixels(at - s.done)
        s.done = at
        settling = part < 1 ? s : nil
        // Many small steps don't add up to a whole line.
        if part >= 1 { view.align() }
        view.invalidate()
    }

    // ---- taps ----

    private var taps = 0
    private var lastTap: TimeInterval = 0
    private var tapAt = CGPoint.zero
    private let linkTap = Later()

    private func count(_ s: Spot, _ since: TimeInterval) {
        let close = hypot(s.x - tapAt.x, s.y - tapAt.y) < near
        taps = close && since - lastTap < Self.doubleTap ? taps + 1 : 1
        lastTap = s.time
        tapAt = CGPoint(x: s.x, y: s.y)
    }

    private func tap(_ s: Spot) {
        linkTap.cancel()
        count(s, down.time)
        let at = view.cellAt(s.x, s.y)
        let hadSelection = view.list.valid && view.list.hasSelection
        let ctrl = view.host?.modifierHeld() == true && pane?.linkMarks(at: at).isEmpty == false && view.host?.takeCtrl() == true
        if usesMouse, options.touchProgram, !hadSelection, !ctrl {
            let cell = view.clamped(at)
            _ = pane?.mouse(key: .left, phase: .press, at: cell, mods: .none)
            _ = pane?.mouse(key: .left, phase: .release, at: cell, mods: .none)
            view.host?.onTap()
            return
        }
        if taps == 2 { return select(at, .word) }
        if taps >= 3 { return select(at, .line) }
        if hadSelection {
            pane?.clearSelection()
            closeMenu()
            return view.invalidate()
        }
        let marks = pane?.linkMarks(at: at) ?? []
        if marks.isEmpty {
            view.host?.onTap()
            return
        }
        view.marks = marks
        // A second tap selects the word instead.
        if ctrl { view.host?.onLink(at) } else { linkTap.after(Self.doubleTap) { [weak self] in self?.view.host?.onLink(at) } }
    }

    private func select(_ at: CellPos, _ by: Granularity) {
        _ = pane?.select(at: view.clamped(at), by: by)
        selected()
    }

    private let press = Later()

    private func heldLong() {
        guard doing == .waiting else { return }
        thump()
        let selected = pane?.select(at: view.clamped(view.cellAt(down.x, down.y)), by: .word)
        if selected == nil || (pane?.selectionText() ?? "").allSatisfy(\.isWhitespace) {
            // Nothing there to select: offer what makes sense on empty ground.
            pane?.clearSelection()
            doing = .ignoring
            pointed = CGRect(x: down.x, y: down.y - 8 * density, width: 1, height: 8 * density)
            openMenu()
            return
        }
        doing = .selecting
        byWord = true
        closeMenu()
        magnify(down.x, down.y)
        view.invalidate()
    }

    // ---- two fingers ----

    private var twoAt: TimeInterval = 0
    private var span: CGFloat = 0
    private var middle = CGPoint.zero
    private var startMiddle = CGPoint.zero
    private var startSize: CGFloat = 0
    private var pinched: Float = 0

    private func pair() -> (Spot, Spot)? { fingers.count < 2 ? nil : (spot(fingers[0]), spot(fingers[1])) }

    private func secondDown() {
        press.cancel()
        guard fingers.count == 2, doing != .selecting, doing != .handle, let (a, b) = pair() else { return }
        settleSwipe()
        doing = .two
        twoAt = max(a.time, b.time)
        span = max(1, hypot(b.x - a.x, b.y - a.y))
        middle = CGPoint(x: (a.x + b.x) / 2, y: (a.y + b.y) / 2)
        startMiddle = middle
        startSize = CGFloat(options.textSize)
        pinched = options.textSize
    }

    private func two() {
        guard let (a, b) = pair() else { return }
        let now = max(1, hypot(b.x - a.x, b.y - a.y))
        let y = (a.y + b.y) / 2
        if doing == .two {
            if options.pinchZoom, abs(now - span) > slop * 2 {
                doing = .pinching
                // Without what it took to tell, however far the fingers got meanwhile.
                span = max(1, span + (now > span ? 2 : -2) * slop)
            } else if abs(y - startMiddle.y) > slop {
                doing = .history
            }
        }
        switch doing {
        case .history: view.dragPixels(y - middle.y)
        case .pinching:
            if view.watching {
                view.zoomBy(now / span)
                span = now
            } else { pinch(now / span) }
        default: break
        }
        middle.y = y
    }

    /// To a size in half points.
    private func pinch(_ by: CGFloat) {
        let size = Float((startSize * by * 2).rounded() / 2)
        guard size != pinched else { return }
        pinched = size
        click()
        view.host?.onTextSize(size, done: false)
    }

    private func secondUp(_ i: Int) {
        if fingers.count > 2 { return }
        switch doing {
        case .two: if fingers[i].timestamp - twoAt < Self.longPress { menu(startMiddle.x, startMiddle.y, usesMouse && options.touchProgram) }
        case .pinching: if !view.watching { view.host?.onTextSize(pinched, done: true) }
        case .history: settle()
        default: return
        }
        // The finger that stays doesn't start something new by itself.
        down = spot(fingers[1 - i])
        last = down
        doing = .nothing
    }

    /// A two-finger tap, or the right mouse button.
    private func menu(_ x: CGFloat, _ y: CGFloat, _ program: Bool) {
        let at = view.clamped(view.cellAt(x, y))
        if program, options.menuClick != .always {
            _ = pane?.mouse(key: .right, phase: .press, at: at, mods: .none)
            _ = pane?.mouse(key: .right, phase: .release, at: at, mods: .none)
            return
        }
        switch options.menuClick {
        case .menu, .always:
            thump()
            view.host?.onMenu()
        case .paste: view.host?.onAction(view.list.valid && view.list.hasSelection ? "copy" : "paste")
        case .off: break
        }
    }

    // ---- the next tab or pane ----

    private var swipeFrom: CGFloat = 0

    /// Given up: it goes back to where it was.
    private func settleSwipe() { if doing == .swiping { view.host?.onSwiped(nil) } }

    // ---- selecting ----

    private var byWord = false
    private var grabbed = End.end
    private var grab = CGPoint.zero
    private var drag = CGPoint.zero
    private var scrolling = 0
    private let edge = Later()

    private func grab(_ h: End, _ s: Spot) {
        grabbed = h
        let spot = spotOf(h)
        // The middle of the line above the handle is what's pointed at.
        grab = CGPoint(x: s.x - spot.x, y: s.y - (spot.y - CGFloat(view.metrics?.cellHeight ?? 0) / 2))
        doing = .handle
        byWord = false
        closeMenu()
    }

    private func dragSelection(_ x: CGFloat, _ y: CGFloat) {
        drag = CGPoint(x: x, y: y)
        updateSelection()
        let (px, py) = byWord ? (x, y) : (x - grab.x, y - grab.y)
        magnify(px, py)
        guard let h = view.metrics.map({ CGFloat($0.cellHeight) }) else { return }
        // Past the edge it scrolls, faster with the distance.
        scrollAt(py < 0 ? min(8, Int(1 - py / h)) : py > view.high ? -min(8, Int(1 + (py - view.high) / h)) : 0)
    }

    private func scrollAt(_ lines: Int) {
        if lines != 0, scrolling == 0 { edge.after(Self.edgeStep) { [weak self] in self?.scrollOn() } }
        scrolling = lines
    }

    private func scrollOn() {
        guard scrolling != 0, doing == .selecting || doing == .handle || doing == .mouseSelect else { return }
        view.align()
        _ = pane?.scrollHistory(lines: Int32(scrolling))
        updateSelection()
        edge.after(Self.edgeStep) { [weak self] in self?.scrollOn() }
    }

    private func updateSelection() {
        guard let pane, let m = view.metrics else { return }
        defer { view.invalidate() }
        if byWord || doing == .mouseSelect {
            _ = pane.selectTo(at: view.clamped(view.cellAt(drag.x, drag.y)))
            return
        }
        guard let now = pane.selection() else { return }
        let anchor = grabbed == .end ? now.start : now.end
        // Handles sit between two cells: take the one inside the selection.
        let half = CGFloat(m.cellWidth) * view.scale(m) / 2
        let to = view.clamped(view.cellAt(drag.x - grab.x + (grabbed == .end ? -half : half), drag.y - grab.y))
        _ = pane.selectRange(anchor: anchor, head: to)
        let before = (to.row, to.col) < (anchor.row, anchor.col)
        let after = (to.row, to.col) > (anchor.row, anchor.col)
        if grabbed == .end ? before : after { grabbed = grabbed == .end ? .start : .end }
        if pane.selection() != now { click() }
    }

    private func endSelecting() {
        guard doing == .selecting || doing == .handle else { return }
        scrolling = 0
        edge.cancel()
        endLoupe()
        selected()
    }

    /// There's a new selection: what can be done with it?
    func selected() {
        guard pane?.selection() != nil else { return }
        if options.autoCopy { view.host?.onAction("auto_copy") }
        view.invalidate()
        openMenu()
    }

    private var loupe: UITextLoupeSession?

    private func magnify(_ x: CGFloat, _ y: CGFloat) {
        let at = view.cellAt(x, y)
        let cell = view.points(view.cellRect(Int(at.col), Int(at.row)))
        let point = CGPoint(x: min(max(x / density, 0), view.bounds.width), y: min(max(cell.midY, 0), view.bounds.height))
        if let loupe { loupe.move(to: point, withCaretRect: cell, trackingCaret: false) } else { loupe = UITextLoupeSession.begin(at: point, fromSelectionWidgetView: nil, in: view) }
    }

    private func endLoupe() {
        loupe?.invalidate()
        loupe = nil
    }

    private var radius: CGFloat { (9 * density).rounded() }

    /// Where a handle points: a corner of its cell, at the bottom.
    private func spotOf(_ h: End) -> CGPoint {
        let at = h == .start ? view.list.selectionStart : view.list.selectionEnd
        let cell = view.cellRect(at.col, at.row)
        return CGPoint(x: (h == .start ? cell.minX : cell.maxX).rounded(), y: cell.maxY.rounded())
    }

    /// Which way a handle hangs, and from where: into the view at its edges.
    private func hang(_ h: End) -> (left: Bool, at: CGPoint) {
        var p = spotOf(h)
        let size = 2 * radius
        let room = view.bounds.size
        p.y = min(p.y, (room.height * density).rounded() - size)
        let left = h == .start ? p.x >= size : p.x + size > room.width * density
        return (left, p)
    }

    private func handleAt(_ x: CGFloat, _ y: CGFloat) -> End? {
        guard view.list.valid, view.list.hasSelection, byTouch else { return nil }
        return End.allCases.filter(shown).map { h -> (End, CGFloat) in
            let (left, p) = hang(h)
            return (h, hypot(x - p.x - (left ? -radius : radius), y - p.y - radius))
        }
        .filter { $0.1 < 24 * density }.min { $0.1 < $1.1 }?.0
    }

    private func shown(_ h: End) -> Bool { (0..<view.rows).contains((h == .start ? view.list.selectionStart : view.list.selectionEnd).row) }

    /// Selected with a finger; a mouse needs no handles.
    private var byTouch = true

    func draw(_ painter: Painter, _ atlas: Atlas) {
        guard view.list.hasSelection, byTouch else { return }
        for h in End.allCases where shown(h) {
            let (left, p) = hang(h)
            painter.entry(atlas.handle(start: left, radius: radius), p.x, p.y, options.accent)
        }
    }

    // ---- the bar with Copy and so on ----

    private lazy var editMenu = UIEditMenuInteraction(delegate: self)
    private var menuOpen = false
    private var pointed = CGRect.zero
    private var forSelection = false

    private func openMenu() {
        forSelection = view.list.valid && pane?.selection() != nil
        // What was just selected has to be drawn first: it says where the bar goes.
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { [weak self] in
            guard let self, view.window != nil else { return }
            let at = target
            editMenu.presentEditMenu(with: UIEditMenuConfiguration(identifier: nil, sourcePoint: CGPoint(x: at.midX, y: at.midY)))
        }
    }

    private func closeMenu() { if menuOpen { editMenu.dismissMenu() } }

    func selectionGone() { if forSelection, menuOpen { closeMenu() } }

    func selectionMoved() { if menuOpen { editMenu.updateVisibleMenuPosition(animated: false) } }

    /// What the bar is about, in points.
    private var target: CGRect {
        guard forSelection, view.list.valid, view.list.hasSelection else { return view.points(pointed) }
        let (a, b) = (view.list.selectionStart, view.list.selectionEnd)
        let (first, last) = (view.points(view.cellRect(a.col, a.row)), view.points(view.cellRect(b.col, b.row)))
        var r = a.row != b.row ? CGRect(x: 0, y: first.minY, width: view.bounds.width, height: last.maxY - first.minY) : first.union(last)
        if byTouch { r.size.height += radius * 2 / density }
        let seen = r.intersection(view.bounds)
        return seen.isNull ? CGRect(x: view.bounds.midX, y: r.minY < 0 ? 0 : view.bounds.maxY, width: 1, height: 1) : seen
    }

    // ---- mouse and trackpad ----

    private(set) var hovering = false
    private(set) var pointer: UIPointerInteraction?
    private var button = MouseKey.none
    private let wheel = UIPanGestureRecognizer()
    private let pad = UIPanGestureRecognizer()
    private let zoom = UIPinchGestureRecognizer()

    func attach() {
        view.addInteraction(editMenu)
        let pointer = UIPointerInteraction(delegate: self)
        view.addInteraction(pointer)
        self.pointer = pointer
        view.addGestureRecognizer(UIHoverGestureRecognizer(target: self, action: #selector(hovered)))
        for (g, kind, does) in [(wheel, UIScrollTypeMask.discrete, #selector(wheeled)), (pad, .continuous, #selector(padded))] {
            g.allowedScrollTypesMask = kind
            // Fingers are none of its business.
            g.allowedTouchTypes = []
            g.addTarget(self, action: does)
            view.addGestureRecognizer(g)
        }
        zoom.allowedTouchTypes = [UITouch.TouchType.indirectPointer.rawValue as NSNumber]
        zoom.addTarget(self, action: #selector(zoomed))
        view.addGestureRecognizer(zoom)
    }

    private func spot(_ g: UIGestureRecognizer) -> Spot {
        let at = g.location(in: view)
        return Spot(x: at.x * density, y: at.y * density, out: g.location(in: nil), time: CACurrentMediaTime())
    }

    private func mouseDown(_ s: Spot, _ event: UIEvent?) {
        byTouch = false
        view.host?.onTouched()
        stopFling()
        paneChanged()
        if view.host?.takesFocus() != false { view.requestFocus() }
        drag = CGPoint(x: s.x, y: s.y)
        let mods = KeyMods(event?.modifierFlags ?? [])
        let mask = event?.buttonMask ?? .primary
        button = mask.contains(.secondary) ? .right : mask.contains(.button(3)) ? .middle : .left
        let at = view.cellAt(s.x, s.y)
        // Shift keeps the mouse for goatty, as on the desktop.
        let program = usesMouse && !mods.shift
        let opens = options.linkMouse == .click && !program || options.linkMouse != .off && (mods.ctrl || mods.logo)
        if button == .left, opens, pane?.linkMarks(at: at).isEmpty == false {
            view.host?.onLink(at)
            return
        }
        if button == .right, !program || options.menuClick == .always { return menu(s.x, s.y, false) }
        if program {
            doing = .mouseProgram
            _ = pane?.mouse(key: button, phase: .press, at: view.clamped(at), mods: mods)
            return
        }
        if button == .middle {
            if options.middleClickPastes { view.host?.onAction("paste") }
            return
        }
        count(s, s.time)
        switch taps {
        case 1: pane?.clearSelection()
        case 2: _ = pane?.select(at: view.clamped(at), by: .word)
        default: _ = pane?.select(at: view.clamped(at), by: .line)
        }
        closeMenu()
        doing = .mouseSelect
        view.invalidate()
    }

    private func mouseMoved(_ s: Spot, _ event: UIEvent?) {
        switch doing {
        case .mouseProgram: _ = pane?.mouse(key: button, phase: .move, at: view.clamped(view.cellAt(s.x, s.y)), mods: KeyMods(event?.modifierFlags ?? []))
        case .mouseSelect:
            if pane?.selection() == nil {
                if hypot(s.x - tapAt.x, s.y - tapAt.y) < 3 * density { return }
                _ = pane?.select(at: view.clamped(view.cellAt(tapAt.x, tapAt.y)), by: .character)
            }
            drag = CGPoint(x: s.x, y: s.y)
            updateSelection()
            scrollAt(s.y < 0 ? 1 : s.y > view.high ? -1 : 0)
        default: break
        }
    }

    private func mouseUp(_ s: Spot, _ event: UIEvent?) {
        if doing == .mouseProgram { _ = pane?.mouse(key: button, phase: .release, at: view.clamped(view.cellAt(s.x, s.y)), mods: KeyMods(event?.modifierFlags ?? [])) }
        if doing == .mouseSelect, options.autoCopy, pane?.selection() != nil { view.host?.onAction("auto_copy") }
        scrolling = 0
        edge.cancel()
        doing = .nothing
        button = .none
    }

    /// A mouse's wheel, which has notches.
    @objc private func wheeled() {
        let dy = wheel.translation(in: view).y
        wheel.setTranslation(.zero, in: view)
        guard wheel.state == .began || wheel.state == .changed, dy != 0, pane != nil else { return }
        paneChanged()
        stopFling()
        let s = spot(wheel)
        let at = view.clamped(view.cellAt(s.x, s.y))
        if case .history = pane?.scrollAt(lines: Int32(dy > 0 ? options.scrollLines : -options.scrollLines), at: at, mods: KeyMods(wheel.modifierFlags)) { view.align() }
        view.invalidate()
    }

    /// Two fingers on a trackpad.
    @objc private func padded() {
        let share = CGFloat(options.touchpadSpeed) / 100 * density
        switch pad.state {
        case .began:
            paneChanged()
            stopFling()
            programLines = 0
            down = spot(pad)
            doing = .scrolling
        case .changed:
            let by = pad.translation(in: view)
            pad.setTranslation(.zero, in: view)
            if view.pans, abs(by.x) > abs(by.y) { view.pan(by.x * density) } else { scroll(by.y * share, spot(pad)) }
        case .ended:
            doing = .nothing
            release(pad.velocity(in: view).y * share)
        case .cancelled, .failed:
            doing = .nothing
            settle()
        default: break
        }
    }

    /// A pinch on a trackpad.
    @objc private func zoomed() {
        guard options.pinchZoom else { return }
        switch zoom.state {
        case .began:
            startSize = CGFloat(options.textSize)
            pinched = options.textSize
        case .changed:
            if view.watching {
                view.zoomBy(zoom.scale)
                zoom.scale = 1
            } else { pinch(zoom.scale) }
        case .ended, .cancelled: if !view.watching { view.host?.onTextSize(pinched, done: true) }
        default: break
        }
    }

    @objc private func hovered(_ g: UIHoverGestureRecognizer) {
        guard let pane else { return }
        hovering = g.state == .began || g.state == .changed
        let s = spot(g)
        let at = view.cellAt(s.x, s.y)
        let mods = KeyMods(g.modifierFlags)
        let opens = options.linkMouse == .click || options.linkMouse == .ctrlClick && (mods.ctrl || mods.logo)
        view.marks = hovering && opens ? pane.linkMarks(at: at) : []
        if usesMouse, g.state == .changed { _ = pane.mouse(key: .none, phase: .move, at: view.clamped(at), mods: mods) }
    }
}

extension Touch: UIEditMenuInteractionDelegate {
    func editMenuInteraction(_ interaction: UIEditMenuInteraction, menuFor configuration: UIEditMenuConfiguration, suggestedActions: [UIMenuElement]) -> UIMenu? {
        let add = { (title: String, does: @escaping (TerminalView) -> Void) in UIAction(title: title) { [weak self] _ in if let self { does(view) } } }
        // Copy, Paste and Select all are the phone's own: only those may paste without asking.
        var all = suggestedActions
        if forSelection {
            all.append(add("Find") { $0.host?.onAction("find_selection") })
            all.append(add("Share") { $0.host?.onAction("share_selection") })
        }
        all.append(add("More") { $0.host?.onMenu() })
        return UIMenu(children: all)
    }

    func editMenuInteraction(_ interaction: UIEditMenuInteraction, targetRectFor configuration: UIEditMenuConfiguration) -> CGRect { target }

    func editMenuInteraction(_ interaction: UIEditMenuInteraction, willPresentMenuFor configuration: UIEditMenuConfiguration, animator: UIEditMenuInteractionAnimating) { menuOpen = true }

    func editMenuInteraction(_ interaction: UIEditMenuInteraction, willDismissMenuFor configuration: UIEditMenuConfiguration, animator: UIEditMenuInteractionAnimating) { menuOpen = false }
}

extension Touch: UIPointerInteractionDelegate {
    func pointerInteraction(_ interaction: UIPointerInteraction, styleFor region: UIPointerRegion) -> UIPointerStyle? {
        guard view.marks.isEmpty, let m = view.metrics else { return nil }
        return UIPointerStyle(shape: .verticalBeam(length: CGFloat(m.cellHeight) / density))
    }
}

extension TerminalView {
    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) { touch.began(touches, event) }
    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) { touch.moved(touches, event) }
    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) { touch.ended(touches, event) }
    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) { touch.cancelled() }
}
