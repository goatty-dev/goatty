@testable import Goatty
import XCTest

/// Edits as keyboards make them, and what a shell's line looks like after.
final class ImeShadowTests: XCTestCase {
    private var line = ""
    private var log: [String] = []
    private var moved = 0
    private lazy var shadow = ImeShadow(
        send: { [unowned self] delete, text in
            log.append(delete > 0 ? "-\(delete)\(text)" : text)
            for _ in 0..<delete where !line.isEmpty { line.unicodeScalars.removeLast() }
            line += text
        },
        move: { [unowned self] in moved += $0 }
    )

    private func edit(_ f: (ImeShadow) -> Void) {
        f(shadow)
        shadow.flush()
    }

    func testPlainTyping() {
        for c in "ls -l" { edit { $0.commit(String(c)) } }
        XCTAssertEqual(line, "ls -l")
        XCTAssertEqual(log.count, 5)
        edit { $0.commit("\n") }
        XCTAssertEqual(shadow.all, "")
    }

    func testAutocorrectReplacesTheWord() {
        for c in "teh" { edit { $0.commit(String(c)) } }
        edit { $0.replace(0..<3, "the") }
        edit { $0.commit(" ") }
        XCTAssertEqual(line, "the ")
        XCTAssertEqual(log[3], "-2he")
    }

    func testBackspaceOnAnEmptyFieldStillReachesTheShell() {
        line = "from history"
        edit { $0.deleteBackward() }
        XCTAssertEqual(line, "from histor")
        edit { $0.commit("x") }
        for _ in 0..<3 { edit { $0.deleteBackward() } }
        XCTAssertEqual(line, "from hist")
    }

    func testEmojiAreOneCharacter() {
        edit { $0.commit("a😀") }
        edit { $0.deleteBackward() }
        XCTAssertEqual(line, "a")
        edit { $0.commit("👍🏽") }
        edit { $0.deleteBackward() }
        XCTAssertEqual(line, "a")
    }

    func testASharedHighSurrogateIsNotSplit() {
        edit { $0.commit("😀") }
        edit { $0.replace(0..<2, "😁") }
        XCTAssertEqual(log.last, "-1😁")
    }

    func testJapaneseIsHeldBackUntilItIsDone() {
        for w in ["k", "か", "かn", "かん", "かんじ"] { edit { $0.compose(w) } }
        XCTAssertEqual(line, "")
        XCTAssertEqual(shadow.pending, "かんじ")
        edit { $0.compose("漢字") }
        edit { $0.commit("漢字") }
        XCTAssertEqual(line, "漢字")
        XCTAssertEqual(shadow.pending, "")
        // A partly accepted phrase: some is committed, the rest goes on.
        edit {
            $0.commit("今日")
            $0.compose("は")
        }
        XCTAssertEqual(line, "漢字今日")
        XCTAssertEqual(shadow.pending, "は")
        edit { $0.finishComposing() }
        XCTAssertEqual(line, "漢字今日は")
    }

    func testMovingTheCursorMovesTheShells() {
        edit { $0.commit("abc") }
        shadow.select(3..<3)
        XCTAssertEqual(moved, 0)
        shadow.select(1..<1)
        XCTAssertEqual(moved, -2)
        edit { $0.commit("x") }
        XCTAssertEqual(log.last, "x")
    }

    func testBatchesAreOneChange() {
        edit { $0.commit("foo") }
        edit {
            for _ in 0..<3 { $0.deleteBackward() }
            $0.commit("bar")
        }
        XCTAssertEqual(log, ["foo", "-3bar"])
    }

    func testLongLinesAreForgottenAtTheStart() {
        for _ in 0..<3000 { edit { $0.commit("a") } }
        XCTAssertEqual(line.count, 3000)
        edit { $0.deleteBackward() }
        XCTAssertEqual(line.count, 2999)
    }
}
