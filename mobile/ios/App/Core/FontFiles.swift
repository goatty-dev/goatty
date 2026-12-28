import CoreText
import UIKit

/// Fonts the user imported, by file name. The settings refer to them by it.
enum FontFiles {
    private static let dir = URL.applicationSupportDirectory.appendingPathComponent("fonts")
    private static let loaded = Mutex<(main: String?, fallbacks: [String], fonts: FontSet)?>(nil)
    private static let most = 64 << 20

    static func all() -> [String] { ((try? FileManager.default.contentsOfDirectory(atPath: dir.path)) ?? []).sorted { $0.lowercased() < $1.lowercased() } }

    private static func file(_ name: String) -> URL? {
        let url = dir.appendingPathComponent(name)
        return url.lastPathComponent == name && FileManager.default.fileExists(atPath: url.path) ? url : nil
    }

    /// A name for people: `JetBrainsMono-Regular.ttf` becomes `JetBrainsMono`.
    static func label(_ name: String) -> String {
        let bare = (name as NSString).deletingPathExtension
        return (bare.hasSuffix("-Regular") ? String(bare.dropLast(8)) : bare).replacingOccurrences(of: "_", with: " ")
    }

    /// The terminal's fonts. Fonts that are gone are left out.
    static func set(_ main: String?, _ fallbacks: [String]) -> FontSet {
        loaded.with { l in
            if let l, l.main == main, l.fallbacks == fallbacks { return l.fonts }
            let fonts = FontSet(main: main.flatMap(file), fallbacks: fallbacks.compactMap(file))
            l = (main, fallbacks, fonts)
            return fonts
        }
    }

    /// For a sample of it outside of a terminal.
    static func uiFont(main: String?, fallbacks: [String], size: CGFloat, bold: Bool = false, ligatures: Bool = true) -> UIFont {
        set(main, fallbacks).font(bold ? DisplayList.bold : 0, size, ligatures: ligatures) as UIFont
    }

    struct Imported {
        let name: String
        let monospaced: Bool
    }

    /// Copies a font file into the app. Throws with a reason if it isn't one.
    static func importFont(_ from: URL) throws -> Imported {
        let open = from.startAccessingSecurityScopedResource()
        defer { if open { from.stopAccessingSecurityScopedResource() } }
        let shown = from.lastPathComponent
        let failed = { (why: String) in PlatformError.Failed(why: why) }
        let size = try from.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0
        if size > most { throw failed("The file is too large for a font.") }
        let data = try Data(contentsOf: from)
        if data.isEmpty { throw failed("The file is empty.") }
        let kinds: [[UInt8]] = [[0, 1, 0, 0], Array("OTTO".utf8), Array("true".utf8), Array("ttcf".utf8)]
        guard kinds.contains(Array(data.prefix(4))) else { throw failed("\(shown) isn't a font. Use a .ttf, .otf or .ttc file.") }
        guard let found = CTFontManagerCreateFontDescriptorsFromData(data as CFData) as? [CTFontDescriptor], !found.isEmpty else { throw failed("This phone can't read \(shown).") }
        var name = String(shown.map { $0.isASCII && ($0.isLetter || $0.isNumber || " ._+-".contains($0)) ? $0 : "_" }.suffix(80))
        while name.hasPrefix(".") { name.removeFirst() }
        if name.isEmpty { name = "font.ttf" }
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let to = dir.appendingPathComponent(name)
        // A new file, not new contents: the old one may be on screen.
        do { try data.write(to: to, options: .atomic) } catch { throw failed("The font can't be saved.") }
        loaded.with { $0 = nil }
        return Imported(name: name, monospaced: FontSet.isMonospaced(to))
    }

    static func delete(_ name: String) {
        if let url = file(name) { try? FileManager.default.removeItem(at: url) }
        loaded.with { $0 = nil }
    }
}
