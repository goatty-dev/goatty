import SwiftUI

/// SVG path data, as far as the mark needs it: absolute M, L, H, V, C and Z.
private func outline(_ d: String) -> Path {
    let scanner = Scanner(string: d)
    var path = Path()
    var command: Character = "M"
    var n: [CGFloat] = []
    while !scanner.isAtEnd {
        if let number = scanner.scanDouble() {
            n.append(CGFloat(number))
        } else if let letter = scanner.scanCharacter() {
            command = letter
            n = []
            if letter == "Z" { path.closeSubpath() }
        }
        let at = path.currentPoint ?? .zero
        switch command {
        case "M" where n.count == 2:
            path.move(to: CGPoint(x: n[0], y: n[1]))
            // What follows without a letter are lines.
            command = "L"
        case "L" where n.count == 2: path.addLine(to: CGPoint(x: n[0], y: n[1]))
        case "H" where n.count == 1: path.addLine(to: CGPoint(x: n[0], y: at.y))
        case "V" where n.count == 1: path.addLine(to: CGPoint(x: at.x, y: n[0]))
        case "C" where n.count == 6:
            path.addCurve(to: CGPoint(x: n[4], y: n[5]), control1: CGPoint(x: n[0], y: n[1]), control2: CGPoint(x: n[2], y: n[3]))
        default: continue
        }
        n = []
    }
    return path
}

private struct Mark {
    let accent: Color
    let ear: Color
    let head: Color
    let edge: Color
    let face: Color
}

/// goatty's mark in the theme's colors, mixed as on the desktop (`ui/brand.rs`). Drawn 256 wide and high.
private func drawMark(_ context: GraphicsContext, _ m: Mark) {
    func line(_ d: String, _ color: Color, _ width: CGFloat) {
        context.stroke(outline(d), with: .color(color), style: StrokeStyle(lineWidth: width, lineCap: .round, lineJoin: .round))
    }
    func area(_ d: String, _ color: Color) {
        context.fill(outline(d), with: .color(color))
    }
    line("M88 83C66 80 53 65 58 49C62 35 79 31 88 41C92 45 91 51 87 55", m.accent, 17)
    line("M168 83C190 80 203 65 198 49C194 35 177 31 168 41C164 45 165 51 169 55", m.accent, 17)
    area("M61 106C49 97 32 95 20 99C13 101 17 110 23 117C33 130 46 136 61 129V106Z", m.accent)
    area("M29 107C38 106 48 110 54 117C43 118 35 114 29 107Z", m.ear)
    area("M195 106C207 97 224 95 236 99C243 101 239 110 233 117C223 130 210 136 195 129V106Z", m.accent)
    area("M227 107C218 106 208 110 202 117C213 118 221 114 227 107Z", m.ear)
    area("M113 201H143C142 215 137 224 128 230C119 224 114 215 113 201Z", m.accent)
    let head = "M90 73H166C189.196 73 208 91.804 208 115V167C208 190.196 189.196 209 166 209H90C66.804 209 48 190.196 48 167V115C48 91.804 66.804 73 90 73Z"
    area(head, m.head)
    line(head, m.edge, 6)
    line("M83 109L106 130L83 151", m.face, 13)
    line("M146 133H174", m.face, 13)
    line("M115 188.5H143C145.167 188 149.7 186 150.5 182", m.face, 8)
}

/// How light a color looks, from 0 to 1.
private func markLuminance(_ color: UInt32) -> Double {
    func linear(_ shift: UInt32) -> Double {
        let c = Double(color >> shift & 0xff) / 255
        return c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4)
    }
    return 0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0)
}

struct Logo: View {
    let size: CGFloat

    private var mark: Mark {
        let bg: UInt32 = goatty.bg
        let fg: UInt32 = goatty.text
        let black: UInt32 = 0xff000000
        let dark = goatty.dark
        // On light themes the head stays a dark terminal.
        let share = min(0.75, 0.16 / max(0.01, markLuminance(fg)))
        let head: UInt32 = dark ? lerp(bg, fg, 0.04) : lerp(black, fg, share)
        let ear: UInt32 = lerp(goatty.accent, black, 0.44)
        let edge: UInt32 = lerp(head, dark ? fg : bg, 0.16)
        let face: UInt32 = dark ? fg : bg
        return Mark(accent: goatty.accent.c, ear: ear.c, head: head.c, edge: edge.c, face: face.c)
    }

    var body: some View {
        let colors = mark
        return Canvas { context, area in
            var scaled = context
            scaled.scaleBy(x: area.width / 256, y: area.height / 256)
            drawMark(scaled, colors)
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}

/// The name as it's written: in the terminal's font. The color is the mark's job.
struct Wordmark: View {
    var size: CGFloat = 24

    var body: some View {
        Text(verbatim: "goatty")
            .font(.custom("JetBrainsMonoNF-Bold", size: size, relativeTo: .title))
            .kerning(-0.06 * size)
            .foregroundStyle(goatty.text.c)
            .lineLimit(1).fixedSize()
            .accessibilityAddTraits(.isHeader)
    }
}

/// Mark and name, for the top of the first screen.
struct Brand: View {
    var body: some View {
        HStack(spacing: 10) {
            Logo(size: 36)
            Wordmark()
        }
    }
}
