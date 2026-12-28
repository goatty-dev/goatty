@testable import Goatty
import XCTest

private let LINE: CGFloat = 40
private let GIVE: CGFloat = 200

/// A terminal with `history` lines over it, scrolled by a finger like the view does it.
private final class Text {
    var history: Int
    var offset: Int
    let travel = Travel()

    init(_ history: Int, _ offset: Int = 0) {
        self.history = history
        self.offset = offset
        travel.give = GIVE
    }

    /// Where the newest line is, in pixels from its place. Never jumps.
    var y: CGFloat { CGFloat(offset) * LINE + travel.fraction + travel.pull }

    func drag(_ dy: CGFloat) {
        let left = travel.loosen(dy)
        if left == 0 { return }
        let step = travel.by(left, line: LINE, above: history - offset, below: offset)
        offset += step.lines
        if step.rest != 0 { travel.pullOn(step.rest) }
    }

    func fling(_ dy: CGFloat) -> Bool {
        let step = travel.by(dy, line: LINE, above: history - offset, below: offset)
        offset += step.lines
        return step.rest == 0
    }
}

final class TravelTests: XCTestCase {
    func testFollowsTheFingerBetweenLines() {
        let t = Text(100)
        var way: CGFloat = 0
        for dy: CGFloat in [7, 33, 40, 95, -20, 3, -61] {
            t.drag(dy)
            way += dy
            XCTAssertEqual(t.y, way, accuracy: 0.1)
            XCTAssertTrue((0...LINE).contains(t.travel.fraction))
        }
    }

    /// At the first line the text must not go down line by line and snap back.
    func testPastTheFirstLineItOnlyGivesWay() {
        let t = Text(10, 9)
        var last = t.y
        var step = CGFloat.greatestFiniteMagnitude
        for _ in 0..<200 {
            t.drag(13)
            XCTAssertGreaterThanOrEqual(t.y, last)
            if t.travel.pull > 0 {
                XCTAssertLessThanOrEqual(t.y - last, step + 0.01)
                step = t.y - last
            }
            last = t.y
            XCTAssertLessThan(t.travel.fraction, LINE)
        }
        XCTAssertEqual(t.offset, 10)
        XCTAssertEqual(t.travel.fraction, 0)
        XCTAssertTrue(t.travel.pull > GIVE / 2 && t.travel.pull < GIVE)
    }

    func testPastTheLastLineToo() {
        let t = Text(10)
        for _ in 0..<50 { t.drag(-20) }
        XCTAssertEqual(t.offset, 0)
        XCTAssertEqual(t.travel.fraction, 0)
        XCTAssertLessThan(t.travel.pull, -GIVE / 2)
        // The way back is the same, and then it scrolls again.
        for _ in 0..<50 { t.drag(20) }
        XCTAssertEqual(t.y, 0, accuracy: 0.5)
        t.drag(50)
        XCTAssertEqual(t.y, 50, accuracy: 0.5)
    }

    func testAFlingStopsDeadAtTheEnd() {
        let t = Text(3)
        XCTAssertTrue(t.fling(100))
        for _ in 0..<6 {
            XCTAssertFalse(t.fling(100))
            XCTAssertEqual(t.y, 3 * LINE)
        }
    }

    func testSpringsBackWithoutSwinging() {
        let t = Text(0)
        t.drag(300)
        var last = t.travel.pull
        t.travel.release(1)
        var now = 1.0
        while t.travel.spring(now) {
            XCTAssertTrue((0...last).contains(t.travel.pull))
            last = t.travel.pull
            now += 0.008
        }
        XCTAssertEqual(t.y, 0)
        XCTAssertTrue((0.1...0.5).contains(now - 1), "took \(now - 1)")
    }

    func testAFlingsRestIsSmall() {
        let t = Text(0)
        t.travel.release(0, t.travel.bump(30000))
        var most: CGFloat = 0
        var now = 0.0
        while t.travel.spring(now) {
            most = max(most, t.travel.pull)
            now += 0.008
        }
        XCTAssertTrue(most > 5 && most < GIVE / 2, "\(most)")
    }

    func testAFingerCatchesItOnTheWayBack() {
        let t = Text(0)
        t.drag(200)
        t.travel.release(0)
        t.travel.spring(0.04)
        let at = t.y
        t.drag(0.01)
        XCTAssertEqual(t.y, at, accuracy: 0.1)
        t.drag(10)
        XCTAssertGreaterThan(t.y, at)
    }

    func testOlderLinesTakeOverWhatWasPulled() {
        let t = Text(5, 5)
        t.drag(150)
        let at = t.y
        t.history = 50
        t.offset += t.travel.adopt(line: LINE, above: t.history - t.offset)
        XCTAssertEqual(t.y, at, accuracy: 0.1)
        XCTAssertEqual(t.travel.pull, 0)
        t.drag(25)
        XCTAssertEqual(t.y, at + 25, accuracy: 0.1)
    }
}
