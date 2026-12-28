import Foundation
import GoattyFrames

/// A frame from the core, as `render.rs` lays it out: a header, a table of
/// rows, the contents of rows the last frame didn't have, images and text.
final class DisplayList {
    /// The layout this app knows, `LAYOUT_VERSION` in the core.
    static let layout = 1
    private static let magic: Int32 = 0x474d4631

    private var buffer = UnsafeMutableRawBufferPointer.allocate(byteCount: 64 * 1024, alignment: 16)
    private(set) var valid = false

    deinit { buffer.deallocate() }

    /// Reads the next frame with `pull`, which works like `goatty_frame`. False when the pane is gone.
    func read(_ pull: (UnsafeMutableRawBufferPointer) -> Int) -> Bool {
        var size = pull(buffer)
        while size < 0 {
            buffer.deallocate()
            buffer = .allocate(byteCount: -size + -size / 2, alignment: 16)
            size = pull(buffer)
        }
        guard size > 0, words[0] == Self.magic else { return false }
        valid = true
        return true
    }

    func clear() { valid = false }

    var words: UnsafePointer<Int32> { UnsafePointer(buffer.baseAddress!.assumingMemoryBound(to: Int32.self)) }

    /// UTF-16.
    var text: UnsafePointer<UInt16> { UnsafePointer((buffer.baseAddress! + Int(words[31])).assumingMemoryBound(to: UInt16.self)) }

    private func head(_ i: Int) -> Int { Int(words[i]) }
    private func color(_ i: Int) -> UInt32 { UInt32(bitPattern: words[i]) }

    var cols: Int { head(4) }
    var rows: Int { head(5) }
    /// Rows before the viewport's first one, for scrolling smoothly.
    var above: Int { head(6) }
    var displayOffset: Int { head(7) }
    var history: Int { head(8) }
    var unfetched: Int { head(34) }
    var background: UInt32 { color(18) }

    /// -1: hidden.
    var cursorCol: Int { head(9) }
    var cursorRow: Int { head(10) }
    var cursorShape: Int { head(11) }
    var cursorColor: UInt32 { color(12) }
    var cursorCells: Int { head(13) }
    var cursorText: Int { head(14) }
    var cursorTextLen: Int { head(15) }
    var cursorTextStyle: Int { head(16) }
    var cursorTextColor: UInt32 { color(17) }

    /// Where typed text goes, also while the cursor is hidden; -1: nowhere.
    var caretCol: Int { head(19) }
    var caretRow: Int { head(20) }
    var stateSeq: Int { head(26) }

    /// Milliseconds until predicted characters give up; -1: there are none.
    var predictionMs: Int { head(33) }

    var watching: Bool { head(3) & 1 << 1 != 0 }
    var hasSelection: Bool { head(3) & 1 << 2 != 0 }
    var newOutput: Bool { head(3) & 1 << 3 != 0 }
    var connected: Bool { head(3) & 1 << 4 != 0 }
    var selectionStart: (col: Int, row: Int) { (head(22), head(23)) }
    var selectionEnd: (col: Int, row: Int) { (head(24), head(25)) }

    /// Rows in the table: `above` and then `rows`.
    var tableRows: Int { head(28) }
    func rowHash(_ i: Int) -> UInt64 {
        let at = head(27) + i * 3
        return UInt64(color(at)) | UInt64(color(at + 1)) << 32
    }
    /// Where the row's contents start in `words`; 0: as in the last frame.
    func rowContents(_ i: Int) -> Int { head(head(27) + i * 3 + 2) }

    var imageCount: Int { head(30) }
    func image(_ i: Int) -> Picture {
        let at = head(29) + i * 13
        let f = { (n: Int) in CGFloat(Float(bitPattern: self.color(at + n))) }
        return Picture(
            id: UInt64(color(at)) | UInt64(color(at + 1)) << 32, x: f(2), y: f(3), cols: f(4), rows: f(5),
            left: f(6), top: f(7), right: f(8), bottom: f(9), layer: head(at + 10), width: head(at + 11), height: head(at + 12))
    }

    /// An image: where it is in cells, which part of it, and its size in pixels.
    struct Picture {
        let id: UInt64
        let x, y, cols, rows, left, top, right, bottom: CGFloat
        let layer, width, height: Int
        static let belowBackground = 0
        static let belowText = 1
        static let aboveText = 2
    }

    static let bold = 1
    static let italic = 2
    static let underline = 4
    static let undercurl = 8
    static let strike = 16
    /// One character per cell, all of them ASCII.
    static let ascii = 32
}

/// A pane of the core, as a terminal draws it.
final class PaneSource {
    let pane: Pane
    private let number: UInt64

    init(_ pane: Pane) {
        self.pane = pane
        number = pane.id()
    }

    func frame(_ into: UnsafeMutableRawBufferPointer, forget: Bool) -> Int {
        Int(goatty_frame(number, into.baseAddress!.assumingMemoryBound(to: UInt8.self), into.count, forget))
    }

    /// As RGBA, premultiplied.
    func image(_ id: UInt64, _ into: UnsafeMutableRawBufferPointer) -> Bool {
        goatty_image(number, id, into.baseAddress!.assumingMemoryBound(to: UInt8.self), into.count)
    }
}
