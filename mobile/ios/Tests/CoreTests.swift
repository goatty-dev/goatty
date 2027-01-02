@testable import Goatty
import GoattyFrames
import UIKit
import XCTest

final class CoreTests: XCTestCase {
    func testLayout() { XCTAssertEqual(goatty_layout_version(), 1) }

    /// A page that comes is made before the one it replaces goes, and both show the same pane.
    @MainActor func testAViewThatGoesLeavesTheNewOnesWatch() throws {
        let core = try XCTUnwrap(Running.app).state.core
        let (old, new, pane) = (NSObject(), NSObject(), UInt64.max)
        let told = Mutex<[String]>([])
        core.watchPane(pane, by: old) { told.with { $0.append("old") } }
        core.paneDirty(pane: pane)
        core.watchPane(pane, by: new) { told.with { $0.append("new") } }
        core.unwatchPane(pane, by: old)
        core.paneDirty(pane: pane)
        XCTAssertEqual(told.with { $0 }, ["old", "new"])
        core.unwatchPane(pane, by: new)
        core.paneDirty(pane: pane)
        XCTAssertEqual(told.with { $0 }.count, 2)
    }

    /// The text the keyboard is shown: what was typed, after a space that keeps a held Backspace going.
    @MainActor func testSomethingIsAlwaysLeftOfTheCursor() throws {
        let view = TerminalView(still: false)
        let all = { view.textRange(from: view.beginningOfDocument, to: view.endOfDocument).flatMap(view.text) }
        let cursor = { view.offset(from: view.beginningOfDocument, to: view.selectedTextRange!.start) }
        XCTAssertEqual(all(), " ")
        XCTAssertEqual(cursor(), 1)
        view.setMarkedText("né", selectedRange: NSRange(location: 2, length: 0))
        XCTAssertEqual(all(), " né")
        XCTAssertEqual(cursor(), 3)
        XCTAssertEqual(view.markedTextRange.flatMap(view.text), "né")
        XCTAssertNil(view.position(from: view.endOfDocument, offset: 1))
        view.replace(try XCTUnwrap(view.markedTextRange), withText: "")
        XCTAssertEqual(all(), " ")
    }
}
