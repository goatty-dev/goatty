import SwiftUI
import UniformTypeIdentifiers

@MainActor
struct FontsScreen: View {
    let state: AppState
    @State private var version = 0
    @State private var fonts: [String] = []
    @State private var picking = false

    init(state: AppState) { self.state = state }

    private var settings: Settings { state.core.settings }

    private var shown: Settings {
        var s = settings
        s.fontSize = min(max(s.fontSize, 12), 20)
        return s
    }

    private func change(_ f: @escaping (inout Settings) -> Void) {
        state.run({ [core = state.core] in core.change(f) })
    }

    var body: some View {
        Page("Font", onBack: { state.back() }) {
            TerminalPreview(s: shown, version: version)
            all
            if fonts.contains(where: { $0 != settings.font }) { fallbacks }
        }
        .bottom { PrimaryButton("Import a font", .download, wide: true) { picking = true } }
        .onChange(of: version, initial: true) { fonts = FontFiles.all() }
        .fileImporter(isPresented: $picking, allowedContentTypes: [.data], allowsMultipleSelection: true) { result in
            switch result {
            case .success(let urls): for url in urls { add(url) }
            case .failure(let error): state.say(error.words)
            }
        }
    }

    private var all: some View {
        RowGroup {
            FontRow(name: "JetBrains Mono", detail: "Comes with goatty, has all icons", on: settings.font == nil, onPick: { change { $0.font = nil } }, onDelete: nil)
            ForEach(fonts, id: \.self) { f in
                FontRow(name: FontFiles.label(f), detail: f, on: settings.font == f, onPick: { use(f) }, onDelete: { delete(f) })
            }
        }
    }

    @ViewBuilder private var fallbacks: some View {
        SectionTitle("For signs the font lacks")
        RowGroup {
            ForEach(fonts.filter { $0 != settings.font }, id: \.self) { f in
                SwitchItem(FontFiles.label(f), on: settings.fontFallbacks.contains(f)) { on in fallBack(f, on) }
            }
        }
    }

    private func use(_ f: String) {
        change { s in
            s.font = f
            s.fontFallbacks.removeAll { $0 == f }
        }
    }

    private func fallBack(_ f: String, _ on: Bool) {
        change { s in
            if on {
                s.fontFallbacks.append(f)
            } else {
                s.fontFallbacks.removeAll { $0 == f }
            }
        }
    }

    private func delete(_ f: String) {
        change { s in
            if s.font == f { s.font = nil }
            s.fontFallbacks.removeAll { $0 == f }
        }
        state.run({ FontFiles.delete(f) }, done: { _ in version += 1 })
    }

    private func add(_ url: URL) {
        state.run({ try FontFiles.importFont(url) }, done: { made in
            version += 1
            if made.monospaced {
                change { $0.font = made.name }
            } else {
                state.say("\(FontFiles.label(made.name)) isn't monospaced. It can fill in for missing signs.")
            }
        })
    }
}

@MainActor
private struct FontRow: View {
    let name: String
    let detail: String
    let on: Bool
    let onPick: () -> Void
    let onDelete: (() -> Void)?

    var body: some View {
        Item(name, detail, detailLines: 1, onClick: onPick).controls {
            if on { Glyph(.check, "Chosen", tint: goatty.accent.c) }
            if let onDelete { IconAction(.trash, "Delete \(name)", action: onDelete) }
        }
    }
}

/// A piece of a terminal with these settings. Its height stays, whatever the text size.
@MainActor
struct TerminalPreview: View {
    let s: Settings
    let version: Int
    // Like the terminal's, but without its rest after a while: here it's what one looks at.
    @State private var lit = true

    init(s: Settings, version: Int = 0) {
        self.s = s
        self.version = version
    }

    private struct Blinking: Equatable {
        let blink: Bool
        let cursor: Cursor
    }

    private func face(bold: Bool) -> Font {
        Font(FontFiles.uiFont(main: s.font, fallbacks: s.fontFallbacks, size: CGFloat(s.fontSize), bold: bold, ligatures: s.ligatures))
    }

    private var lineHeight: CGFloat { CGFloat(s.fontSize * s.lineHeight) }

    var body: some View {
        goatty.terminal[17].c
            .frame(maxWidth: .infinity).frame(height: 124)
            .overlay(alignment: .topLeading) { lines.fixedSize().padding(CGFloat(s.padding) + 8) }
            .clipShape(.round(Round.large))
            .overlay { RoundedRectangle(cornerRadius: Round.large, style: .continuous).strokeBorder(goatty.border.c, lineWidth: 1) }
            .task(id: Blinking(blink: s.cursorBlink, cursor: s.cursor)) {
                lit = true
                while s.cursorBlink && !Task.isCancelled {
                    try? await Task.sleep(for: .milliseconds(530))
                    if Task.isCancelled { break }
                    lit.toggle()
                }
            }
    }

    private var lines: some View {
        VStack(alignment: .leading, spacing: 0) {
            line(prompt + Text(verbatim: "grep '!=' main.rs"))
            line(code)
            HStack(spacing: 0) {
                line(prompt)
                Text(verbatim: " ").frame(height: lineHeight).background { caret }
            }
        }
        .font(face(bold: false))
        .foregroundStyle(goatty.terminal[16].c)
    }

    private func line(_ text: Text) -> some View { text.lineLimit(1).frame(height: lineHeight) }

    private var prompt: Text {
        let folder = Text(verbatim: "~/code ").font(face(bold: true)).foregroundStyle(goatty.terminal[4].c)
        let sign = Text(verbatim: "$ ").foregroundStyle(goatty.terminal[2].c)
        return folder + sign
    }

    private var code: Text {
        let word = Text(verbatim: "if ").foregroundStyle(goatty.terminal[5].c)
        let test = Text(verbatim: "a != b && c >= 0 { ")
        let value = Text(verbatim: "0O1lI").foregroundStyle(goatty.terminal[3].c)
        let end = Text(verbatim: " }")
        return word + test + value + end
    }

    @ViewBuilder private var caret: some View {
        let color: Color = lit ? goatty.terminal[18].c : Color.clear
        switch s.cursor {
        case .block: color
        case .bar: color.frame(width: 2).frame(maxWidth: .infinity, alignment: .leading)
        case .underline: color.frame(height: 2).frame(maxHeight: .infinity, alignment: .bottom)
        }
    }
}
