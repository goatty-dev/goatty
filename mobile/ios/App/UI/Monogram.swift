import SwiftUI

/// One or two letters that stand for a name: the first of its first two words.
func monogram(_ name: String) -> String {
    let between = #"[^\p{L}\p{N}\p{So}\p{M}\u200d\ufe0f]+"#
    let words = name.replacingOccurrences(of: between, with: " ", options: .regularExpression).split(separator: " ")
    // A `Character` is what a reader takes for one.
    guard let first = words.first?.first else { return "?" }
    // An emoji is a sign of its own.
    if !(first.isLetter || first.isNumber) { return String(first) }
    var both = String(first)
    if words.count > 1, let second = words[1].first, second.isLetter || second.isNumber { both.append(second) }
    return both.uppercased()
}

/// Of the terminal's colors those that don't look like trouble, and three between two of them: with few colors, two workspaces too often get the same.
private let HUES: [(Int, Int)] = [(4, 4), (5, 5), (6, 6), (2, 2), (3, 3), (4, 5), (5, 3), (2, 3)]

/// Which of `HUES` a workspace has, always the same one.
func hueOf(_ uid: String) -> Int {
    var h: Int32 = 7
    for c in uid.utf16 { h = h &* 31 &+ Int32(c) }
    let mixed = h ^ Int32(bitPattern: UInt32(bitPattern: h) >> 15)
    let count = HUES.count
    return (Int(mixed) % count + count) % count
}

/// What's drawn on a plate in `hue`, and the plate.
@MainActor func shades(_ hue: Color) -> (Color, Color) {
    let dark = goatty.dark
    let color = UInt32(hue)
    let toward: UInt32 = dark ? 0xffffffff : 0xff000000
    let front = lerp(color, toward, dark ? 0.35 : 0.45)
    let back = over(color.alpha(dark ? 0.24 : 0.18), goatty.card)
    return (front.c, back.c)
}

/// A workspace's sign, the same wherever it's shown.
struct Monogram: View {
    let uid: String
    let name: String
    var size: CGFloat = 44
    var shape: RoundedRectangle?

    private func terminal(_ at: Int) -> UInt32 {
        goatty.terminal.indices.contains(at) ? goatty.terminal[at] : goatty.accent
    }

    var body: some View {
        let hue = HUES[hueOf(uid)]
        let (front, back) = shades(lerp(terminal(hue.0), terminal(hue.1), 0.5).c)
        let text = monogram(name)
        let pair = text.count > 1 && (text.first?.isLetter == true || text.first?.isNumber == true)
        let points: CGFloat = size * (pair ? 0.36 : 0.44)
        // Part of a drawing: it doesn't grow with the phone's text size, or it wouldn't fit.
        return Text(verbatim: text).font(.custom("Inter-SemiBold", fixedSize: points)).foregroundStyle(front).lineLimit(1).fixedSize()
            .frame(width: size, height: size)
            .background(back, in: shape ?? .round(size * 0.3))
            .accessibilityHidden(true)
    }
}
