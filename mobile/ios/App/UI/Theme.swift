import SwiftUI

/// goatty's colors, made from the terminal's theme by the core. `Root` keeps them up to date.
@MainActor @Observable
final class Palette {
    static let shared = Palette()
    fileprivate(set) var colors: UiColors?
    func set(_ new: UiColors) { if colors != new { colors = new } }
}

/// The colors to draw with. A view that reads them is drawn again when the theme changes.
@MainActor var goatty: UiColors { Palette.shared.colors! }

extension UInt32 {
    /// Of a color as the core writes it, 0xAARRGGBB.
    var c: Color { Color(.sRGB, red: Double(self >> 16 & 0xff) / 255, green: Double(self >> 8 & 0xff) / 255, blue: Double(self & 0xff) / 255, opacity: Double(self >> 24) / 255) }
    var ui: UIColor { UIColor(red: CGFloat(self >> 16 & 0xff) / 255, green: CGFloat(self >> 8 & 0xff) / 255, blue: CGFloat(self & 0xff) / 255, alpha: CGFloat(self >> 24) / 255) }

    /// The other half of `c`: what a color picker gave.
    init(_ color: Color) {
        var (r, g, b, a) = (CGFloat(0), CGFloat(0), CGFloat(0), CGFloat(0))
        UIColor(color).getRed(&r, green: &g, blue: &b, alpha: &a)
        let byte = { (v: CGFloat) in UInt32(Swift.min(Swift.max(v, 0), 1) * 255 + 0.5) }
        self = byte(a) << 24 | byte(r) << 16 | byte(g) << 8 | byte(b)
    }
}

/// `other`'s share is `by`.
func lerp(_ one: UInt32, _ other: UInt32, _ by: Double) -> UInt32 {
    stride(from: UInt32(0), through: 24, by: 8).reduce(0) { all, shift in
        let (a, b) = (Double(one >> shift & 0xff), Double(other >> shift & 0xff))
        return all | UInt32((a + (b - a) * by).rounded()) << shift
    }
}

/// This color, seen through onto an opaque one.
func over(_ top: UInt32, _ bottom: UInt32) -> UInt32 { lerp(bottom, top | 0xff000000, Double(top >> 24) / 255) | 0xff000000 }

extension UInt32 {
    func alpha(_ a: Double) -> UInt32 { self & 0xffffff | UInt32((a * 255).rounded()) << 24 }
}

extension Tone {
    var back: Color { container.c }
    var front: Color { text.c }
}

/// The app's text styles, by the same names as on Android. They grow with the phone's text size.
enum Style {
    case headlineLarge, headlineMedium, headlineSmall
    case titleLarge, titleMedium, titleSmall
    case bodyLarge, bodyMedium, bodySmall
    case labelLarge, labelMedium, labelSmall

    /// Size, line height, weight, and what it grows like.
    fileprivate var look: (size: CGFloat, line: CGFloat, font: String, like: Font.TextStyle) {
        switch self {
        case .headlineLarge: (28, 34, "Inter-Bold", .title)
        case .headlineMedium: (24, 30, "Inter-SemiBold", .title2)
        case .headlineSmall: (20, 26, "Inter-SemiBold", .title3)
        case .titleLarge: (18, 24, "Inter-SemiBold", .headline)
        case .titleMedium: (16, 22, "Inter-SemiBold", .headline)
        case .titleSmall: (14, 20, "Inter-SemiBold", .subheadline)
        case .bodyLarge: (16, 23, "Inter-Regular", .body)
        case .bodyMedium: (14, 20, "Inter-Regular", .subheadline)
        case .bodySmall: (12, 17, "Inter-Regular", .footnote)
        case .labelLarge: (14, 20, "Inter-Medium", .subheadline)
        case .labelMedium: (12, 16, "Inter-Medium", .footnote)
        case .labelSmall: (11, 15, "Inter-Medium", .caption2)
        }
    }

    var font: Font { .custom(look.font, size: look.size, relativeTo: look.like) }

    /// In the terminal's font, for commands and addresses.
    var mono: Font { .custom("JetBrainsMonoNF-Regular", size: look.size, relativeTo: look.like) }

    /// Inter's own line height is 1.21 times its size.
    var spacing: CGFloat { max(0, look.line - look.size * 1.21) }

    /// For UIKit's fields.
    func uiFont(mono: Bool = false) -> UIFont {
        let l = look
        let font = UIFont(name: mono ? "JetBrainsMonoNF-Regular" : l.font, size: l.size) ?? .systemFont(ofSize: l.size)
        return UIFontMetrics(forTextStyle: .body).scaledFont(for: font)
    }
}

extension View {
    /// The app's text style, and a color: `Text("Hosts").style(.titleLarge, goatty.text.c)`.
    func style(_ s: Style, _ color: Color? = nil, mono: Bool = false) -> some View {
        font(mono ? s.mono : s.font).lineSpacing(s.spacing).foregroundStyle(color ?? goatty.text.c)
    }
}

/// How round things are.
enum Round {
    static let extraSmall: CGFloat = 6
    static let small: CGFloat = 8
    static let medium: CGFloat = 12
    static let large: CGFloat = 18
    static let extraLarge: CGFloat = 22
}

extension Shape where Self == RoundedRectangle {
    /// `.round(Round.medium)`
    static func round(_ radius: CGFloat) -> RoundedRectangle { RoundedRectangle(cornerRadius: radius, style: .continuous) }
}

extension View {
    /// Filled with `color`, with round corners.
    func plate(_ color: Color, _ radius: CGFloat = Round.medium) -> some View { background(color, in: .round(radius)) }
}
