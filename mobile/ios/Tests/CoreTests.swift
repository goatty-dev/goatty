import GoattyFrames
import XCTest

final class CoreTests: XCTestCase {
    func testLayout() { XCTAssertEqual(goatty_layout_version(), 1) }
}
