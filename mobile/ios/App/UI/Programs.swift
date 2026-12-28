import CoreText
import SwiftUI

private extension Agent {
    /// A coding agent's logo, and whether it takes the text's color.
    var logo: (String, Bool) {
        switch self {
        case .claudeCode: ("agent_claude_code", false)
        case .codex: ("agent_codex", false)
        case .openCode: ("agent_opencode", true)
        case .antigravity: ("agent_antigravity", false)
        case .gemini: ("agent_gemini_cli", false)
        case .copilot: ("agent_copilot", false)
        case .cursor: ("agent_cursor", true)
        case .goose: ("agent_goose", true)
        case .pi: ("agent_pi", true)
        case .amp: ("agent_amp", false)
        case .qwen: ("agent_qwen", false)
        }
    }
}

/// What runs, as on goatty's tabs.
struct ProgramMark: View {
    let icon: ProgramIcon
    var size: CGFloat = 16
    /// `goatty.text.c` unless something else is given.
    var tint: Color?

    var body: some View {
        let color = tint ?? goatty.text.c
        switch icon {
        case .agent(let agent):
            let (logo, plain) = agent.logo
            Image(logo).resizable().renderingMode(plain ? .template : .original).scaledToFit()
                .frame(width: size, height: size).foregroundStyle(color).accessibilityHidden(true)
        case .bot:
            Glyph(.bot, size: size, tint: color)
        case .terminal:
            Glyph(.squareTerminal, size: size, tint: color)
        case .glyph(let glyph, let ansi):
            Outline(glyph: glyph, size: size, color: own(ansi) ?? color)
        }
    }

    private func own(_ ansi: UInt8?) -> Color? {
        guard let ansi, goatty.terminal.indices.contains(Int(ansi)) else { return nil }
        return goatty.terminal[Int(ansi)].c
    }
}

/// The terminal font's own icons are wider than the cell they stand in: as text they'd be cut off.
private struct Outline: View {
    let glyph: String
    let size: CGFloat
    let color: Color

    var body: some View {
        Ink(drawn: outline(glyph)).fill(color).frame(width: size, height: size).accessibilityHidden(true)
    }
}

private struct Ink: Shape {
    /// As the font has it: its y axis points up.
    let drawn: Path

    func path(in rect: CGRect) -> Path {
        let ink = drawn.boundingRect
        if ink.isEmpty { return Path() }
        // As much air around it as the drawn icons have.
        let by = min(rect.width, rect.height) * 0.92 / max(ink.width, ink.height)
        let place = CGAffineTransform(translationX: rect.midX, y: rect.midY).scaledBy(x: by, y: -by).translatedBy(x: -ink.midX, y: -ink.midY)
        return drawn.applying(place)
    }
}

@MainActor private var outlines: [String: Path] = [:]

@MainActor private func outline(_ glyph: String) -> Path {
    if let known = outlines[glyph] { return known }
    let font = CTFontCreateWithName("JetBrainsMonoNF-Regular" as CFString, 100, nil)
    let all = CGMutablePath()
    var x: CGFloat = 0
    for scalar in glyph.unicodeScalars {
        // Beyond the BMP it's two halves, and the glyph is at the first.
        let chars = Array(String(scalar).utf16)
        var found = [CGGlyph](repeating: 0, count: chars.count)
        guard CTFontGetGlyphsForCharacters(font, chars, &found, chars.count) else { continue }
        if let path = CTFontCreatePathForGlyph(font, found[0], nil) {
            all.addPath(path, transform: CGAffineTransform(translationX: x, y: 0))
        }
        var advance = CGSize.zero
        CTFontGetAdvancesForGlyphs(font, .horizontal, found, &advance, 1)
        x += advance.width
    }
    let made = Path(all)
    outlines[glyph] = made
    return made
}

/// The same on a plate, for lists.
struct ProgramTile: View {
    let icon: ProgramIcon
    var size: CGFloat = 38
    var badge: Color?

    var body: some View {
        ProgramMark(icon: icon, size: size * 0.55).frame(width: size, height: size).plate(goatty.control.c, size * 0.3).badged(badge)
    }
}

extension ProgramReport {
    /// What an agent is doing, in a word or two.
    func words() -> String? {
        switch state {
        case .working: percent.map { "\($0) %" } ?? "Working"
        case .blocked: waiting
        case .done: "Done"
        case .error: "Failed"
        case .idle: nil
        }
    }

    private var waiting: String {
        switch waitsFor {
        case .permission: "Needs permission"
        case .answer: "Has a question"
        case .signIn: "Needs a login"
        case nil: "Needs you"
        }
    }

    @MainActor func tone() -> Tone {
        switch state {
        case .working: goatty.accentTone
        case .blocked: goatty.warningTone
        case .done: goatty.successTone
        case .error: goatty.dangerTone
        case .idle: goatty.neutralTone
        }
    }
}

/// On a line of its own: next to a name it would leave no room for it.
struct ReportLine: View {
    let report: ProgramReport?

    var body: some View {
        if let report, let words = report.words() {
            let color = report.tone().front
            HStack(spacing: 5) {
                sign(report.state, color)
                Text(words).style(.bodyMedium, color).lineLimit(1)
            }
        }
    }

    @ViewBuilder private func sign(_ state: ProgramState, _ color: Color) -> some View {
        switch state {
        case .working: Spinner(size: 12, color: color)
        case .blocked: Glyph(.hand, size: 13, tint: color)
        case .error: Glyph(.circleX, size: 13, tint: color)
        default: Glyph(.circleCheck, size: 13, tint: color)
        }
    }
}

extension Activity {
    /// The dot for something that happened out of sight.
    @MainActor func color() -> Color {
        switch self {
        case .output: goatty.muted.c
        case .finished: goatty.success.c
        case .failed: goatty.danger.c
        case .bell: goatty.warning.c
        }
    }

    func words() -> String {
        switch self {
        case .output: "New output"
        case .finished: "Command finished"
        case .failed: "Command failed"
        case .bell: "Rang the bell"
        }
    }
}
