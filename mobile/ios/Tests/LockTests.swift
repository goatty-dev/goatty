@testable import Goatty
import GoattyCore
import XCTest

@MainActor
final class LockTests: XCTestCase {
    func testLocksWhenItWasAwayLongEnough() {
        var now = 0.0
        let lock = Lock(.off, clock: { now })
        XCTAssertFalse(lock.locked)
        lock.left()
        now = 59
        lock.returned(.afterMinute)
        XCTAssertFalse(lock.locked)
        lock.left()
        now += 60
        lock.returned(.afterMinute)
        XCTAssertTrue(lock.locked)
        lock.open()
        XCTAssertFalse(lock.locked)
        lock.returned(.onOpen)
        XCTAssertFalse(lock.locked, "it wasn't away")
    }

    func testStartsLocked() {
        XCTAssertTrue(Lock(.afterFifteen).locked)
        XCTAssertFalse(Lock(.off).locked)
    }
}
