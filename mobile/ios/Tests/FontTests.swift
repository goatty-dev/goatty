import CoreText
@testable import Goatty
import XCTest

/// Letters stay in their cells: the cursor, the selection and a finger only know cells.
final class FontTests: XCTestCase {
    private func bundled(_ name: String) throws -> URL { try XCTUnwrap(Bundle.main.url(forResource: name, withExtension: "ttf")) }

    func testALongRunEndsWhereItsCellsEnd() {
        let fonts = FontSet(main: nil, fallbacks: [])
        let text = String(repeating: "the quick brown fox -> 0123456789 != jumps over it ", count: 4)
        for size in stride(from: CGFloat(16), through: 60, by: 0.75) {
            for ligatures in [false, true] {
                let m = Metrics(fonts, textSize: size, lineHeight: 1.2, ligatures: ligatures)
                for style in 0..<4 {
                    XCTAssertTrue(m.isEven(style), "the quick way works for size \(size), style \(style)")
                    XCTAssertEqual(m.width(text, style), CGFloat(text.count * m.cellWidth), accuracy: 1, "size \(size), style \(style)")
                }
            }
        }
    }

    func testAFontThatIsNotMonospacedIsNoticed() throws {
        let inter = try bundled("inter_regular")
        XCTAssertFalse(FontSet.isMonospaced(inter))
        XCTAssertTrue(FontSet.isMonospaced(try bundled("JetBrainsMonoNerdFont-Bold")))
        XCTAssertFalse(Metrics(FontSet(main: inter, fallbacks: []), textSize: 30, lineHeight: 1.2, ligatures: false).isEven(0))
    }

    /// Icons a font lacks come from goatty's.
    func testIconsStayWithAnImportedFont() throws {
        let font = FontSet(main: try bundled("inter_regular"), fallbacks: []).font(0, 30, ligatures: true)
        let line = CTLineCreateWithAttributedString(NSAttributedString(string: "\u{F07C}", attributes: [.font: font]))
        let run = try XCTUnwrap((CTLineGetGlyphRuns(line) as? [CTRun])?.first)
        let used = (CTRunGetAttributes(run) as NSDictionary)[kCTFontAttributeName as String] as! CTFont
        XCTAssertTrue((CTFontCopyFamilyName(used) as String).contains("JetBrains"), "\(CTFontCopyFamilyName(used))")
    }

    func testFontsCanBeImported() throws {
        let dir = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let mono = dir.appending(path: "My Mono-Regular.ttf")
        try Data(contentsOf: bundled("JetBrainsMonoNerdFont-Bold")).write(to: mono)
        let font = try FontFiles.importFont(mono)
        XCTAssertTrue(font.monospaced)
        XCTAssertEqual(FontFiles.label(font.name), "My Mono")
        XCTAssertTrue(FontFiles.all().contains(font.name))
        FontFiles.delete(font.name)
        XCTAssertFalse(FontFiles.all().contains(font.name))

        for (name, bytes) in [("notes.txt", Data("hello".utf8)), ("empty.ttf", Data()), ("broken.ttf", Data([0, 1, 0, 0] + [UInt8](repeating: 7, count: 50)))] {
            let file = dir.appending(path: name)
            try bytes.write(to: file)
            XCTAssertThrowsError(try FontFiles.importFont(file), name)
        }
    }
}
