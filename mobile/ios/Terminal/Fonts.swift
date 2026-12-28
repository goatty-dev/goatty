import CoreText
import UIKit

/// The terminal's typefaces: regular, bold, italic, bold italic.
final class FontSet {
    static let bundled = ["JetBrainsMonoNF-Regular", "JetBrainsMonoNF-Bold", "JetBrainsMonoNF-Italic", "JetBrainsMonoNF-BoldItalic"]

    /// A look, and what has to be done to a font that hasn't got it.
    struct Face {
        let descriptor: CTFontDescriptor
        let thicken: Bool
        let lean: Bool
    }

    private let faces: [Face]
    /// goatty's own font, which has everything lined up.
    let isBundled: Bool

    /// `main` with goatty's bundled font behind it, so icons work with any
    /// font, then `fallbacks`, then the phone's own fonts (emoji, CJK).
    init(main: URL?, fallbacks: [URL]) {
        let family = { (url: URL) -> [CTFontDescriptor] in CTFontManagerCreateFontDescriptorsFromURL(url as CFURL) as? [CTFontDescriptor] ?? [] }
        let own = main.map(family) ?? []
        let others = fallbacks.compactMap { family($0).first }
        isBundled = own.isEmpty
        faces = (0..<4).map { style in
            let bundled = CTFontDescriptorCreateWithNameAndSize(Self.bundled[style] as CFString, 0)
            guard !own.isEmpty else { return Face(descriptor: Self.with(bundled, others), thicken: false, lean: false) }
            let (bold, italic) = (style & DisplayList.bold != 0, style & DisplayList.italic != 0)
            let has = { (d: CTFontDescriptor, t: CTFontSymbolicTraits) in CTFontGetSymbolicTraits(CTFontCreateWithFontDescriptor(d, 12, nil)).contains(t) }
            // A file may hold a whole family. What's missing of it is made up.
            let best = own.max { a, b in
                let fits = { (d: CTFontDescriptor) in (has(d, .traitBold) == bold ? 1 : 0) + (has(d, .traitItalic) == italic ? 1 : 0) }
                return fits(a) < fits(b)
            } ?? own[0]
            return Face(descriptor: Self.with(best, others + [bundled]), thicken: bold && !has(best, .traitBold), lean: italic && !has(best, .traitItalic))
        }
    }

    private static func with(_ first: CTFontDescriptor, _ more: [CTFontDescriptor]) -> CTFontDescriptor {
        CTFontDescriptorCreateCopyWithAttributes(first, [kCTFontCascadeListAttribute: more] as CFDictionary)
    }

    func face(_ style: Int) -> Face { faces[style & (DisplayList.bold | DisplayList.italic)] }

    func font(_ style: Int, _ size: CGFloat, ligatures: Bool) -> CTFont {
        let f = face(style)
        var lean = CGAffineTransform(a: 1, b: 0, c: 0.2, d: 1, tx: 0, ty: 0)
        let make = { (d: CTFontDescriptor) in f.lean ? CTFontCreateWithFontDescriptor(d, size, &lean) : CTFontCreateWithFontDescriptor(d, size, nil) }
        if ligatures { return make(f.descriptor) }
        let off = ["liga", "clig", "calt"].map { [kCTFontOpenTypeFeatureTag: $0, kCTFontOpenTypeFeatureValue: 0] as [CFString: Any] }
        return make(CTFontDescriptorCreateCopyWithAttributes(f.descriptor, [kCTFontFeatureSettingsAttribute: off] as CFDictionary))
    }

    /// Whether every character is equally wide, as a terminal needs.
    static func isMonospaced(_ file: URL) -> Bool {
        guard let d = (CTFontManagerCreateFontDescriptorsFromURL(file as CFURL) as? [CTFontDescriptor])?.first else { return false }
        return isEven(CTFontCreateWithFontDescriptor(d, 100, nil), 0.5)
    }

    static func isEven(_ font: CTFont, _ off: CGFloat) -> Bool {
        var characters = (UInt16(0x20)...0x7e).map { $0 }
        var glyphs = [CGGlyph](repeating: 0, count: characters.count)
        // One it hasn't got comes from a font behind it.
        guard CTFontGetGlyphsForCharacters(font, &characters, &glyphs, characters.count) else { return false }
        var advances = [CGSize](repeating: .zero, count: glyphs.count)
        CTFontGetAdvancesForGlyphs(font, .horizontal, glyphs, &advances, glyphs.count)
        guard let first = advances.first?.width, first > 0 else { return false }
        return advances.allSatisfy { abs($0.width - first) <= off }
    }
}

/// A font at a size, and the grid it makes. All of it in pixels.
final class Metrics {
    let fonts: FontSet
    let textSize: CGFloat
    let ligatures: Bool
    let faces: [CTFont]
    /// Whole pixels, so backgrounds and lines meet without seams.
    let cellWidth: Int
    let cellHeight: Int
    let baseline: CGFloat
    let underline: CGFloat
    let stroke: CGFloat
    /// The glyphs are stretched by the fraction the grid is off: a run of them has to end where its cells do.
    let stretch: CGFloat
    /// Whether every letter fills its cell exactly, by style.
    private let even: [Bool]

    init(_ fonts: FontSet, textSize: CGFloat, lineHeight: CGFloat, ligatures: Bool) {
        self.fonts = fonts
        self.textSize = textSize
        self.ligatures = ligatures
        faces = (0..<4).map { fonts.font($0, textSize, ligatures: ligatures) }
        let main = faces[0]
        let advance = Self.advance(main, "0")
        cellWidth = max(1, Int(advance.rounded()))
        stretch = advance > 0 ? CGFloat(cellWidth) / advance : 1
        stroke = max(1, (textSize / 14).rounded())
        // The desktop's grid. A tight one may let accents touch the line above.
        cellHeight = max(1, Int((textSize * lineHeight).rounded()))
        let (ascent, descent) = (CTFontGetAscent(main), CTFontGetDescent(main))
        baseline = ((CGFloat(cellHeight) - (ascent + descent)) / 2 + ascent).rounded()
        underline = min(baseline + max(stroke, descent * 0.45), CGFloat(cellHeight) - stroke).rounded(.down)
        even = faces.map { FontSet.isEven($0, 0.01 * textSize / 12) && abs(Self.advance($0, "0") - advance) < 0.01 }
    }

    func isEven(_ style: Int) -> Bool { even[style & (DisplayList.bold | DisplayList.italic)] }
    func font(_ style: Int) -> CTFont { faces[style & (DisplayList.bold | DisplayList.italic)] }

    static func advance(_ font: CTFont, _ text: String) -> CGFloat {
        CGFloat(CTLineGetTypographicBounds(CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: [.font: font])), nil, nil, nil))
    }

    /// How wide text is on the grid's scale.
    func width(_ text: String, _ style: Int = 0) -> CGFloat { Self.advance(font(style), text) * stretch }
}
