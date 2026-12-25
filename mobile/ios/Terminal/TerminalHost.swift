import UIKit

/// What's around the view: menus, sheets, the clipboard.
@MainActor
protocol TerminalHost: AnyObject {
    /// A finger or a mouse button went down on it: it's the one in use now.
    func onTouched()

    /// A plain tap: the terminal wants the keyboard.
    func onTap()

    /// False: something over the terminal is being typed in, and stays so when the terminal is touched.
    func takesFocus() -> Bool

    /// A tap on something that looks like a link.
    func onLink(_ at: CellPos)

    /// The terminal menu.
    func onMenu()

    /// One of the app's or goatty's actions, by name.
    @discardableResult func onAction(_ action: String) -> Bool

    /// goatty's shortcut for a key press, by its action.
    func shortcut(_ key: KeyInput) -> String?

    /// Pinched to `size`; the fingers are up when `done`.
    func onTextSize(_ size: Float, done: Bool)

    /// A finger pulls the whole terminal sideways, by `dx` points since it started.
    func onSwipe(_ dx: CGFloat)

    /// It let go with `velocity` points per second; nil: it wants something else now.
    func onSwiped(_ velocity: CGFloat?)

    func onStatus(_ status: TerminalStatus)

    /// The user typed while the computer can't be reached.
    func onRefused()

    /// A modifier on the key bar applies to the next key.
    func modifierHeld() -> Bool

    /// Ctrl on the key bar, used up by asking.
    func takeCtrl() -> Bool
}

/// What the things around the view show.
struct TerminalStatus: Equatable {
    var cols: Int
    var rows: Int
    /// Lines the view is scrolled back.
    var offset: Int
    var history: Int
    var newOutput: Bool
    var watching: Bool
    var connected: Bool
    var selection: Bool
}

/// How the view looks and feels.
struct TerminalOptions: Equatable {
    /// In points, like `padding`.
    var textSize: Float = 12
    var lineHeight: Float = 1.15
    var ligatures = false
    var padding: Float = 6
    var cursorBlink = true
    /// The keyboard corrects and suggests words.
    var composing = false
    var pinchZoom = true
    var swipe = true
    /// Taps and drags go to programs that use the mouse.
    var touchProgram = true
    var haptics = true
    var autoCopy = false
    var scrollLines = 3
    var touchpadSpeed = 100
    var menuClick = MenuClick.menu
    var middleClickPastes = true
    var linkMouse = LinkMouse.ctrlClick
    var accent: UInt32 = 0xff4c8dff
    var stats = false
    /// At least this many columns; what doesn't fit is panned to. 0: as many as fit.
    var minColumns = 0
}

/// How large a cell is, to know what fits into an area before there's a view in it.
@MainActor
struct CellMeasure {
    private let options: TerminalOptions
    private let scale: CGFloat
    private let cell: Metrics
    private let padding: Int

    init(_ options: TerminalOptions, _ fonts: FontSet) {
        self.options = options
        scale = UIScreen.main.scale
        cell = Metrics(fonts, textSize: CGFloat(options.textSize) * scale, lineHeight: CGFloat(options.lineHeight), ligatures: false)
        padding = 2 * Int((CGFloat(options.padding) * scale).rounded())
    }

    /// Columns in `width` points.
    func columns(_ width: CGFloat) -> Int { (Int((width * scale).rounded()) - padding) / cell.cellWidth }

    func size(_ size: CGSize) -> CellSize {
        CellSize(
            cols: UInt32(max(columns(size.width), options.minColumns, 2)), rows: UInt32(max((Int((size.height * scale).rounded()) - padding) / cell.cellHeight, 1)),
            cellWidth: UInt32(cell.cellWidth), cellHeight: UInt32(cell.cellHeight))
    }
}

/// Something that happens after a while, unless it's called off or put off before.
@MainActor
final class Later {
    private var work: DispatchWorkItem?

    func after(_ seconds: TimeInterval, _ what: @escaping @MainActor () -> Void) {
        work?.cancel()
        let new = DispatchWorkItem { MainActor.assumeIsolated(what) }
        work = new
        DispatchQueue.main.asyncAfter(deadline: .now() + seconds, execute: new)
    }

    func cancel() {
        work?.cancel()
        work = nil
    }
}
