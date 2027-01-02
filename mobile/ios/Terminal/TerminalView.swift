import Metal
import QuartzCore
import UIKit

/// A terminal: draws the pane's frames, and turns touches, keys and the
/// keyboard's edits into input for it. Knows nothing of the app around it but
/// `host`. Everything in here is counted in pixels, unless it says otherwise.
final class TerminalView: UIView {
    weak var host: TerminalHost?
    private(set) var source: PaneSource?
    var pane: Pane? { source?.pane }

    let list = DisplayList()
    private lazy var painter = Painter { [weak self] id, into in self?.source?.image(id, into) ?? false }
    let stats = Stats()
    private var statsLabel: UILabel?
    private var fonts: FontSet?
    private(set) var options = TerminalOptions()
    var metrics: Metrics? { painter.atlas?.metrics }

    /// Only shows what a pane has: no touch, no typing, no say in the shell's size.
    let still: Bool

    /// Something else is typed in now, and nothing gives the terminal the focus back.
    var covered = false

    /// The core has something new to draw. Set on any thread.
    private let news = Mutex(false)
    private var dirty = true
    private var forget = true
    private var status: TerminalStatus?
    private var seenState = -1

    // ---- where things are ----

    private var padding: CGFloat = 0
    private(set) lazy var touch = Touch(self)

    /// Between two lines, and past the first or the last one.
    private let travel = Travel()

    /// Lines scrolled since the last frame, which the frame doesn't know of.
    private var ahead = 0
    private var zoom: CGFloat = 1
    private var panX: CGFloat = 0
    private(set) var density: CGFloat = UIScreen.main.scale
    var wide: CGFloat { (bounds.width * density).rounded() }
    var high: CGFloat { (bounds.height * density).rounded() }

    // ---- typing ----

    lazy var shadow = ImeShadow(send: { [weak self] in self?.sendText($0, $1) }, move: { [weak self] in self?.moveCursor($0) })
    weak var inputDelegate: UITextInputDelegate?
    lazy var tokenizer: UITextInputTokenizer = UITextInputStringTokenizer(textInput: self)
    /// It has the focus for a real keyboard, but the phone's own stays away.
    var quiet = true
    let nothing = UIView(frame: .zero)
    /// Keys that are down, and repeat.
    var held: [UIKeyboardHIDUsage: KeyInput] = [:]
    let keyRepeat = Later()
    /// Keys the phone's text system deals with, down to up.
    var passed = Set<UIKeyboardHIDUsage>()
    var floating: (at: CGPoint, x: Int, y: Int)?

    private var blinkOn = true
    private var lastInput: TimeInterval = 0
    private var refused = false

    /// Links to underline.
    var marks: [LinkMark] = [] {
        didSet {
            guard marks != oldValue else { return }
            invalidate()
            touch.pointer?.invalidate()
        }
    }

    private(set) lazy var access = RowAccess(self)

    override class var layerClass: AnyClass { CAMetalLayer.self }
    private var metal: CAMetalLayer { layer as! CAMetalLayer }

    init(still: Bool = false) {
        self.still = still
        super.init(frame: .zero)
        metal.device = Gpu.shared?.device
        metal.pixelFormat = .bgra8Unorm
        metal.colorspace = CGColorSpace(name: CGColorSpace.sRGB)
        metal.isOpaque = true
        // While the size changes, what's there stays where it is.
        contentMode = .topLeft
        clipsToBounds = true
        isMultipleTouchEnabled = true
        isUserInteractionEnabled = !still
        inputAssistantItem.leadingBarButtonGroups = []
        inputAssistantItem.trailingBarButtonGroups = []
        guard !still else {
            accessibilityElementsHidden = true
            return
        }
        touch.attach()
        let center = NotificationCenter.default
        for name in [UIWindow.didBecomeKeyNotification, UIWindow.didResignKeyNotification, UIApplication.didBecomeActiveNotification, UIApplication.willResignActiveNotification] {
            center.addObserver(self, selector: #selector(focusChanged), name: name, object: nil)
        }
        center.addObserver(self, selector: #selector(trim), name: UIApplication.didReceiveMemoryWarningNotification, object: nil)
        center.addObserver(self, selector: #selector(voiceOver), name: UIAccessibility.voiceOverStatusDidChangeNotification, object: nil)
    }

    required init?(coder: NSCoder) { fatalError() }

    deinit { link?.invalidate() }

    @objc private func trim() {
        painter.trim()
        Atlas.trim()
    }

    // ---- set up ----

    func show(_ next: PaneSource?) {
        if source === next { return }
        if !still { pane?.focus(on: false) }
        touch.cancel()
        source = next
        painter.forget()
        list.clear()
        forget = true
        travel.reset()
        ahead = 0
        zoom = 1
        panX = 0
        status = nil
        marks = []
        forgetTyped()
        access.reset()
        if !still { pane?.focus(on: hasFocus) }
        resizeNow()
        paneDirty()
    }

    func apply(_ next: TerminalOptions, _ faces: FontSet) {
        let old = options
        let first = fonts == nil
        if !first, old == next, fonts === faces { return }
        let grid = first || fonts !== faces || old.textSize != next.textSize || old.lineHeight != next.lineHeight || old.ligatures != next.ligatures
            || old.padding != next.padding || old.minColumns != next.minColumns
        options = next
        fonts = faces
        if grid { measureText() }
        if old.composing != next.composing, isFirstResponder { reloadInputViews() }
        if old.cursorBlink != next.cursorBlink { restartBlink() }
        invalidate()
    }

    private func measureText() {
        guard let fonts else { return }
        painter.atlas = Atlas.shared(fonts, textSize: CGFloat(options.textSize) * density, lineHeight: CGFloat(options.lineHeight), ligatures: options.ligatures)
        // Whole pixels, or every edge is a blend of two colors.
        padding = (CGFloat(options.padding) * density).rounded()
        travel.align()
        resizeSoon()
        invalidate()
    }

    /// Called on any thread when the core has a new frame.
    nonisolated func paneDirty() {
        let known = news.with { n in
            defer { n = true }
            return n
        }
        if known { return }
        DispatchQueue.main.async { MainActor.assumeIsolated { self.wake() } }
    }

    // ---- the next frame ----

    private var link: CADisplayLink?
    private var stale = true

    /// Draw again, soon.
    func invalidate() {
        stale = true
        wake()
    }

    private func wake() {
        guard window != nil else { return }
        if link == nil {
            let new = CADisplayLink(target: Ticker(self), selector: #selector(Ticker.tick))
            new.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 120, preferred: 120)
            new.add(to: .main, forMode: .common)
            link = new
        }
        link?.isPaused = false
    }

    /// The link holds on to its target.
    private final class Ticker: NSObject {
        weak var view: TerminalView?
        init(_ view: TerminalView) { self.view = view }
        @MainActor @objc func tick(_ link: CADisplayLink) { if let view { view.tick() } else { link.invalidate() } }
    }

    private func tick() {
        touch.fling()
        if travel.spring(CACurrentMediaTime()) { stale = true }
        if news.with({ $0 }) || stale { draw() } else { link?.isPaused = true }
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        guard window != nil else {
            link?.invalidate()
            link = nil
            blink.cancel()
            expire.cancel()
            resize.cancel()
            touch.cancel()
            access.stop()
            stopKeys()
            return
        }
        let now = window?.screen.scale ?? density
        if now != density {
            density = now
            measureText()
        }
        focusChanged()
        invalidate()
    }

    // ---- size ----

    private var laidOut = CGSize.zero

    override func layoutSubviews() {
        super.layoutSubviews()
        guard bounds.size != laidOut, bounds.width > 0, bounds.height > 0 else { return }
        let first = laidOut == .zero
        laidOut = bounds.size
        metal.contentsScale = density
        metal.drawableSize = CGSize(width: wide, height: high)
        if first { resizeNow() } else { resizeSoon() }
        // Together with the new size, not a moment later.
        draw(inLayout: true)
        // Of many sizes in one go the last picture may not make it, and an idle terminal draws no other.
        invalidate()
    }

    /// The view's size in cells; nil before it's laid out.
    func cellSize() -> CellSize? {
        guard let m = metrics, wide > 0, high > 0 else { return nil }
        let cols = max(Int((wide - 2 * padding) / CGFloat(m.cellWidth)), 2, options.minColumns)
        let rows = max(Int((high - 2 * padding) / CGFloat(m.cellHeight)), 1)
        return CellSize(cols: UInt32(cols), rows: UInt32(rows), cellWidth: UInt32(m.cellWidth), cellHeight: UInt32(m.cellHeight))
    }

    private let resize = Later()

    /// The keyboard slides in over many frames, and a pinch goes through many
    /// text sizes: the shell only hears of the last one.
    private func resizeSoon() { if !still, wide > 0 { resize.after(0.09) { [weak self] in self?.resizeNow() } } }

    private func resizeNow() {
        resize.cancel()
        if !still, let size = cellSize() { pane?.resize(size: size) }
    }

    /// Pixels to move the grid up so that the cursor stays in view while the grid is taller than the view.
    private func lift(_ m: Metrics) -> CGFloat {
        let line = CGFloat(m.cellHeight) * scale(m)
        let room = high - 2 * padding
        let over = CGFloat(list.rows) * line - room
        if over <= 0 { return 0 }
        if list.displayOffset > 0 || list.caretRow < 0 { return over }
        return min(max(CGFloat(list.caretRow + 1) * line - room, 0), over)
    }

    private static let minFit: CGFloat = 0.4

    /// Another client's grid may be wider than the phone.
    func scale(_ m: Metrics) -> CGFloat {
        guard list.valid, list.watching else { return 1 }
        let fit = (wide - 2 * padding) / CGFloat(list.cols * m.cellWidth)
        return min(max(min(1, max(fit, Self.minFit)) * zoom, Self.minFit), 3)
    }

    private func originX(_ m: Metrics) -> CGFloat {
        let grid = CGFloat(list.cols * m.cellWidth) * scale(m)
        let room = wide - 2 * padding
        if grid <= room { return (padding + (room - grid) / 2).rounded() }
        return (padding - min(max(panX, 0), grid - room)).rounded()
    }

    private func originY(_ m: Metrics) -> CGFloat { (padding - lift(m) + travel.fraction * scale(m) + travel.pull).rounded() }

    /// The cell under a point, also outside the grid's rows.
    func cellAt(_ x: CGFloat, _ y: CGFloat) -> CellPos {
        guard let m = metrics, list.valid else { return CellPos(col: 0, row: 0) }
        let s = scale(m)
        let col = Int(((x - originX(m)) / (CGFloat(m.cellWidth) * s)).rounded(.down))
        let row = Int(((y - originY(m)) / (CGFloat(m.cellHeight) * s)).rounded(.down))
        return CellPos(col: UInt32(min(max(col, 0), max(0, list.cols - 1))), row: Int32(row))
    }

    func clamped(_ at: CellPos) -> CellPos { CellPos(col: at.col, row: min(max(at.row, 0), Int32(max(0, rows - 1)))) }

    var rows: Int { list.valid ? list.rows : 0 }
    var watching: Bool { list.valid && list.watching }

    /// A cell's rectangle in the view.
    func cellRect(_ col: Int, _ row: Int) -> CGRect {
        guard let m = metrics else { return .zero }
        let s = scale(m)
        let (w, h) = (CGFloat(m.cellWidth) * s, CGFloat(m.cellHeight) * s)
        return CGRect(x: originX(m) + CGFloat(col) * w, y: originY(m) + CGFloat(row) * h, width: w, height: h)
    }

    /// The same in points, as UIKit counts.
    func points(_ r: CGRect) -> CGRect { CGRect(x: r.minX / density, y: r.minY / density, width: r.width / density, height: r.height / density) }

    /// How far the grid can be moved sideways; 0: it fits.
    private var panLimit: CGFloat {
        guard let m = metrics, list.valid else { return 0 }
        return max(0, CGFloat(list.cols * m.cellWidth) * scale(m) - (wide - 2 * padding))
    }

    var pans: Bool { panLimit > 0 }

    /// Whether there's more to see when the finger moves by `dx`.
    func canPan(_ dx: CGFloat) -> Bool {
        let limit = panLimit
        let at = min(max(panX, 0), limit)
        return dx > 0 ? at > 0.5 : at < limit - 0.5
    }

    func pan(_ dx: CGFloat) {
        let limit = panLimit
        guard limit > 0 else { return }
        panX = min(max(min(max(panX, 0), limit) - dx, 0), limit)
        invalidate()
    }

    func zoomBy(_ factor: CGFloat) {
        zoom = min(max(zoom * factor, 0.5), 8)
        invalidate()
    }

    // ---- scrolling ----

    /// Lines over and under the view that are here, not only at the host.
    private var above: Int { list.valid ? max(0, list.history - list.displayOffset - ahead) : 0 }
    private var below: Int { list.valid ? max(0, list.displayOffset + ahead) : 0 }

    /// Older lines are on their way: the first one here isn't the first one.
    var awaitsOlder: Bool { list.valid && list.unfetched > 0 }

    private static let give: CGFloat = 72

    /// Move the text by `dy` pixels, down for older output. Returns what an end was in the way of.
    private func travelBy(_ dy: CGFloat) -> CGFloat {
        guard let pane, let m = metrics else { return 0 }
        let s = scale(m)
        let step = travel.by(dy / s, line: CGFloat(m.cellHeight), above: above, below: below)
        if step.lines != 0, case .history = pane.scrollHistory(lines: Int32(step.lines)) { ahead += step.lines }
        invalidate()
        return step.rest * s
    }

    /// A fling moves the text by `dy`. False at an end.
    @discardableResult
    func scrollPixels(_ dy: CGFloat) -> Bool { abs(travelBy(dy)) < 0.5 }

    /// A finger moves the text by `dy`. Past an end the text gives way, less and less.
    func dragPixels(_ dy: CGFloat) {
        travel.give = Self.give * density
        let left = travel.loosen(dy)
        let rest = left != 0 ? travelBy(left) : 0
        if rest != 0 { travel.pullOn(rest) }
        invalidate()
    }

    /// The finger is gone, or a fling got to an end with `velocity`: back to where the text belongs.
    func spring(_ velocity: CGFloat = 0) {
        travel.give = Self.give * density
        if UIAccessibility.isReduceMotionEnabled {
            travel.release(0)
            travel.spring(10)
        } else {
            travel.release(CACurrentMediaTime(), velocity == 0 ? 0 : travel.bump(velocity))
        }
        invalidate()
    }

    /// Pixels to the nearest whole line.
    func toLine() -> CGFloat {
        guard let m = metrics else { return 0 }
        let (part, line) = (travel.fraction, CGFloat(m.cellHeight))
        return (part > line / 2 ? line - part : -part) * scale(m)
    }

    /// Whole lines, for what scrolls by lines.
    func align() {
        travel.align()
        invalidate()
    }

    /// `lines` from the newest one, as far as they are here.
    func scrollTo(_ lines: Int) {
        touch.stopFling()
        travel.reset()
        pane?.scrollTo(offset: UInt32(max(0, lines)))
        invalidate()
    }

    func scrollToBottom() {
        touch.stopFling()
        travel.reset()
        pane?.scrollToBottom()
        invalidate()
    }

    // ---- drawing ----

    private let expire = Later()

    private func pull() {
        guard let source else { return }
        news.with { $0 = false }
        let start = CACurrentMediaTime()
        let drop = forget
        guard list.read({ source.frame($0, forget: drop) }) else { return }
        forget = false
        ahead = 0
        painter.take(list)
        stats.pulled(CACurrentMediaTime() - start, painter.fresh)
        // The oldest lines went away under it.
        if above == 0, travel.fraction != 0 { travel.align() }
        expire.cancel()
        if list.predictionMs >= 0 { expire.after(Double(list.predictionMs + 1) / 1000) { [weak self] in self?.pane?.expirePredictions() } }
        if still { return }
        if list.stateSeq != seenState {
            seenState = list.stateSeq
            touch.paneChanged()
        }
        if list.hasSelection { touch.selectionMoved() } else { touch.selectionGone() }
        if !marks.isEmpty, !touch.hovering { marks = [] }
        let now = TerminalStatus(
            cols: list.cols, rows: list.rows, offset: list.displayOffset, history: list.history + list.unfetched, newOutput: list.newOutput,
            watching: list.watching, connected: list.connected, selection: list.hasSelection)
        if now != status {
            status = now
            // Not in the middle of a layout.
            DispatchQueue.main.async { [weak self] in if let self, status == now { host?.onStatus(now) } }
        }
        access.changed()
    }

    private func draw(inLayout: Bool = false) {
        // In the background the GPU isn't the app's to use.
        guard wide > 0, high > 0, UIApplication.shared.applicationState != .background else {
            link?.isPaused = true
            return
        }
        stale = false
        guard compose() else { return }
        metal.presentsWithTransaction = inLayout
        guard let drawable = metal.nextDrawable() else { return invalidate() }
        guard let commands = painter.encode(to: drawable.texture, background: list.background) else { return }
        if inLayout {
            commands.commit()
            commands.waitUntilScheduled()
            drawable.present()
        } else {
            commands.present(drawable)
            commands.commit()
        }
    }

    /// A picture of what's on screen. Waits for the GPU.
    func picture() -> CGImage? {
        guard wide > 0, high > 0, let gpu = Gpu.shared, compose() else { return nil }
        let (w, h) = (Int(wide), Int(high))
        let d = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .bgra8Unorm, width: w, height: h, mipmapped: false)
        d.usage = [.renderTarget, .shaderRead]
        d.storageMode = .shared
        guard let texture = gpu.device.makeTexture(descriptor: d), let commands = painter.encode(to: texture, background: list.background) else { return nil }
        commands.commit()
        commands.waitUntilCompleted()
        guard commands.status == .completed, let c = CGContext(
            data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGImageAlphaInfo.noneSkipFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue), let pixels = c.data else { return nil }
        texture.getBytes(pixels, bytesPerRow: w * 4, from: MTLRegionMake2D(0, 0, w, h), mipmapLevel: 0)
        return c.makeImage()
    }

    /// Puts the frame together. False: there's none.
    private func compose() -> Bool {
        if news.with({ $0 }) || forget { pull() }
        // What the finger pulled for has arrived.
        if let m = metrics, touch.movesText {
            let lines = travel.adopt(line: CGFloat(m.cellHeight), above: above)
            if lines != 0 { _ = pane?.scrollHistory(lines: Int32(lines)) }
            if news.with({ $0 }) { pull() }
        }
        guard let m = metrics, list.valid else { return false }
        let start = CACurrentMediaTime()
        let s = scale(m)
        followCursor(m, s)
        painter.begin(CGSize(width: wide, height: high))
        painter.from(originX(m), originY(m), s)
        painter.draw(list)
        for mark in marks {
            painter.rect(CGFloat(Int(mark.start) * m.cellWidth), CGFloat(Int(mark.row) * m.cellHeight) + m.underline, CGFloat(Int(mark.end - mark.start) * m.cellWidth), m.stroke, options.accent)
        }
        drawCursor(m)
        drawPending(m)
        painter.from(0, 0)
        // The rows above the first one are drawn for scrolling. None of them looks out at the top.
        painter.rect(0, 0, wide, padding, list.background)
        if !still, let atlas = painter.atlas { touch.draw(painter, atlas) }
        if !list.connected { painter.rect(0, 0, wide, high, fade(list.background, 0.45)) }
        stats.drawn(CACurrentMediaTime() - start)
        showStats(m)
        backgroundColor = UIColor(red: CGFloat(list.background >> 16 & 0xff) / 255, green: CGFloat(list.background >> 8 & 0xff) / 255, blue: CGFloat(list.background & 0xff) / 255, alpha: 1)
        return true
    }

    /// A grid wider than the view: keep the cursor in sight when it moves.
    private var followed = -1

    private func followCursor(_ m: Metrics, _ s: CGFloat) {
        if list.caretCol < 0 || list.caretCol == followed { return }
        followed = list.caretCol
        let room = wide - 2 * padding
        let x = CGFloat(list.caretCol * m.cellWidth) * s
        let limit = CGFloat(list.cols * m.cellWidth) * s - room
        if limit > 0, x < panX + room * 0.1 || x > panX + room * 0.9 { panX = min(max(x - room / 2, 0), limit) }
    }

    private func drawCursor(_ m: Metrics) {
        if list.cursorCol < 0 || !shadow.pending.isEmpty { return }
        // In a picture it looks like it will in a moment.
        let active = (still || hasFocus) && list.connected
        if active, options.cursorBlink, !blinkOn { return }
        let (x, y) = (CGFloat(list.cursorCol * m.cellWidth), CGFloat(list.cursorRow * m.cellHeight))
        let (w, h) = (CGFloat(list.cursorCells * m.cellWidth), CGFloat(m.cellHeight))
        let color = list.cursorColor
        let thick = 2 * density
        guard active else {
            painter.rect(x, y, w, m.stroke, color)
            painter.rect(x, y + h - m.stroke, w, m.stroke, color)
            painter.rect(x, y + m.stroke, m.stroke, h - 2 * m.stroke, color)
            painter.rect(x + w - m.stroke, y + m.stroke, m.stroke, h - 2 * m.stroke, color)
            return
        }
        switch list.cursorShape {
        case 1: painter.rect(x, y + h - thick, w, thick, color)
        case 2: painter.rect(x, y, thick, h, color)
        default:
            painter.rect(x, y, w, h, color)
            if list.cursorTextLen > 0 {
                painter.run(Int(x), Int(y), cells: list.cursorCells, list.cursorTextColor, list.cursorTextStyle, UnsafeBufferPointer(start: list.text + list.cursorText, count: list.cursorTextLen))
            }
        }
    }

    /// What the keyboard is composing, over the grid at the cursor.
    private func drawPending(_ m: Metrics) {
        let text = shadow.pending
        guard !text.isEmpty, list.caretCol >= 0, let atlas = painter.atlas else { return }
        let cells = text.map { m.width(String($0)) > CGFloat(m.cellWidth) * 1.2 ? 2 : 1 }
        let width = cells.reduce(0, +) * m.cellWidth
        var x = max(0, min(list.caretCol * m.cellWidth, list.cols * m.cellWidth - width))
        let y = CGFloat(list.caretRow * m.cellHeight)
        painter.rect(CGFloat(x), y, CGFloat(width), CGFloat(m.cellHeight), list.background)
        painter.rect(CGFloat(x), y + m.underline, CGFloat(width), m.stroke, list.cursorColor)
        var left = shadow.pendingCursor
        for (c, n) in zip(text, cells) {
            if left == 0 { painter.rect(CGFloat(x), y, 2 * density, CGFloat(m.cellHeight), list.cursorColor) }
            left -= String(c).utf16.count
            painter.entry(atlas.cluster(String(c), 0, cells: n), CGFloat(x), y, list.cursorColor)
            x += n * m.cellWidth
        }
        if left == 0 { painter.rect(CGFloat(x), y, 2 * density, CGFloat(m.cellHeight), list.cursorColor) }
    }

    private func showStats(_ m: Metrics) {
        guard options.stats, !still else {
            statsLabel?.removeFromSuperview()
            statsLabel = nil
            return
        }
        let label = statsLabel ?? {
            let l = UILabel()
            l.font = .monospacedSystemFont(ofSize: 11, weight: .regular)
            l.textColor = .white
            l.backgroundColor = .black.withAlphaComponent(0.75)
            l.numberOfLines = 0
            l.textAlignment = .right
            addSubview(l)
            statsLabel = l
            return l
        }()
        guard let text = stats.summary() else { return }
        label.text = text + "\ncell \(m.cellWidth)x\(m.cellHeight)"
        let size = label.sizeThatFits(bounds.size)
        label.frame = CGRect(x: bounds.width - size.width, y: 0, width: size.width, height: size.height)
    }

    // ---- the focus ----

    /// Keys go to it.
    var hasFocus: Bool { isFirstResponder && window?.isKeyWindow == true && UIApplication.shared.applicationState != .background }
    private var told = false

    @objc func focusChanged() {
        if still { return }
        if hasFocus != told {
            told = hasFocus
            pane?.focus(on: told)
        }
        if !told { stopKeys() }
        restartBlink()
        invalidate()
    }

    private let blink = Later()

    private func restartBlink() {
        lastInput = CACurrentMediaTime()
        blink.cancel()
        blinkOn = true
        if options.cursorBlink, hasFocus { blinkSoon() }
    }

    private func blinkSoon() {
        blink.after(0.53) { [weak self] in
            guard let self else { return }
            // An idle terminal draws nothing, so the cursor rests after a while.
            if CACurrentMediaTime() - lastInput > 10 { blinkOn = true } else {
                blinkOn.toggle()
                blinkSoon()
            }
            invalidate()
        }
    }

    // ---- typing ----

    /// False, with a hint to the user, while input would go nowhere.
    func reachable() -> Bool {
        if source == nil { return false }
        if !list.valid || list.connected { return true }
        host?.onRefused()
        return false
    }

    func typed() {
        travel.reset()
        touch.stopFling()
        stats.typed()
        restartBlink()
    }

    /// A short no, for what was typed into nothing.
    func shake() {
        guard layer.animation(forKey: "shake") == nil, !UIAccessibility.isReduceMotionEnabled else { return }
        let a = CAKeyframeAnimation(keyPath: "transform.translation.x")
        a.values = [0, -7, 6, -4, 2, 0]
        a.duration = 0.24
        layer.add(a, forKey: "shake")
    }

    private func sendText(_ delete: Int, _ text: String) {
        guard reachable() else {
            refused = true
            return
        }
        typed()
        pane?.text(delete: UInt32(delete), text: text)
    }

    private func moveCursor(_ by: Int) { for _ in 0..<min(abs(by), 200) { press(by < 0 ? .left : .right) } }

    /// The keyboard finished an edit.
    func edited() {
        let modified = host?.modifierHeld() == true
        shadow.flush()
        // "Ctrl", "c": the letter isn't part of the line. Neither is what never got there.
        if refused { shadow.reset() }
        refused = false
        if modified, shadow.pending.isEmpty, shadow.length > 0 { forgetTyped() }
        invalidate()
    }

    /// The line changed without the keyboard: it must not correct what it remembers.
    func forgetTyped() {
        guard shadow.length > 0 else { return }
        inputDelegate?.textWillChange(self)
        inputDelegate?.selectionWillChange(self)
        shadow.reset()
        inputDelegate?.selectionDidChange(self)
        inputDelegate?.textDidChange(self)
        invalidate()
    }

    /// Something else wrote to the terminal (the key bar, a paste).
    func wrote() {
        forgetTyped()
        typed()
    }

    @objc private func voiceOver() { access.changed() }
}
