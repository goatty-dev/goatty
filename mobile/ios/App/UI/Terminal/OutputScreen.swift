import SwiftUI

private struct Loaded {
    let output: Output
    let commands: [OutputCommand]
    let lastCommand: Int?
    let lines: Int
}

/// Everything a terminal holds, or one command's output, to read, search and copy.
struct OutputScreen: View {
    private let state: AppState
    private let pane: UInt64
    private let last: Bool
    private let find: String?
    @State private var loaded: Loaded?

    init(state: AppState, pane: UInt64, last: Bool, find: String?) {
        self.state = state
        self.pane = pane
        self.last = last
        self.find = find
    }

    var body: some View {
        Group {
            if let loaded {
                page(loaded)
            } else {
                Page("Output", onBack: { state.back() }) { Spinner() }
            }
        }
        .task(id: pane) {
            loaded = await offMain { [core = state.core, pane] () -> Loaded? in
                guard let output = core.app.pane(id: pane)?.output() else { return nil }
                return Loaded(output: output, commands: output.commands(), lastCommand: output.lastCommand().map { Int($0) }, lines: Int(output.lineCount()))
            }
        }
    }

    private func page(_ loaded: Loaded) -> some View {
        let settings = state.core.settings
        let size = CGFloat(settings.fontSize)
        return OutputPage(
            output: loaded.output, commands: loaded.commands, lastCommand: loaded.lastCommand, lines: loaded.lines, last: last, find: find,
            font: { bold in
                FontFiles.uiFont(main: settings.font, fallbacks: settings.fontFallbacks, size: size, bold: bold, ligatures: settings.ligatures)
            },
            fontSize: size, onBack: { state.back() }, onCopied: { state.say($0) }
        )
    }
}

struct OutputPage: View {
    private let output: Output
    private let commands: [OutputCommand]
    private let lines: Int
    private let find: String?
    /// The terminal's font, bold or not.
    private let font: @MainActor (Bool) -> UIFont
    private let fontSize: CGFloat
    private let onBack: () -> Void
    private let onCopied: (String) -> Void

    /// Which command is shown on its own; nil: everything.
    @State private var only: Int?
    @State private var searching: Bool
    @State private var query: String
    @State private var matchCase = false
    @State private var regex = false
    @State private var found = OutputMatches(matches: [], more: false, error: nil)
    @State private var current = 0
    @State private var menu = false
    @State private var wrap = true

    init(
        output: Output, commands: [OutputCommand], lastCommand: Int?, lines: Int, last: Bool, find: String?,
        font: @escaping @MainActor (Bool) -> UIFont, fontSize: CGFloat,
        onBack: @escaping () -> Void = {}, onCopied: @escaping (String) -> Void = { _ in }
    ) {
        self.output = output
        self.commands = commands
        self.lines = lines
        self.find = find
        self.font = font
        self.fontSize = fontSize
        self.onBack = onBack
        self.onCopied = onCopied
        _only = State(initialValue: last ? lastCommand : nil)
        _searching = State(initialValue: find != nil)
        _query = State(initialValue: find ?? "")
    }

    /// What a search depends on.
    private struct Wanted: Equatable {
        let query: String
        let matchCase: Bool
        let regex: Bool
        let searching: Bool
        let from: Int
        let to: Int
    }

    /// What the list scrolls to.
    private struct Spot: Equatable {
        let current: Int
        let found: OutputMatches
    }

    private var shown: OutputCommand? {
        guard let only, commands.indices.contains(only) else { return nil }
        return commands[only]
    }

    /// Said above the output, so the prompt it was typed at needn't be there. Not all of a long one fits.
    private var command: String? {
        guard let said = shown?.command, !said.trimmingCharacters(in: .whitespacesAndNewlines).unicodeScalars.contains("\n") else { return nil }
        return cleanCommand(said)
    }

    /// The first line that's shown, and the one after the last.
    private var range: (from: Int, to: Int) {
        let start = command != nil ? shown?.outputStart : shown?.promptStart
        let from = Int(start ?? 0)
        let end = shown.map { Int($0.outputEnd) } ?? lines
        return (from, max(end, from))
    }

    var body: some View {
        let (from, to) = range
        Page("Output", onBack: onBack, scroll: false) {
            if let command { header(command) }
            if to <= from {
                BodyText("There's no output here.", goatty.muted.c)
            } else {
                listing(from, to)
            }
        }
        .full()
        .actions { actions(to) }
        .bottom(searching) {
            OutputSearch(
                query: $query, matchCase: matchCase, regex: regex, found: found, current: current,
                onCase: { matchCase.toggle() }, onRegex: { regex.toggle() },
                onMove: { by in
                    let count = found.matches.count
                    if count > 0 { current = (current + by + count) % count }
                }
            )
        }
        .task(id: Wanted(query: query, matchCase: matchCase, regex: regex, searching: searching, from: from, to: to)) {
            await search(from, to)
        }
    }

    private func search(_ from: Int, _ to: Int) async {
        guard searching, !query.isEmpty else {
            found = OutputMatches(matches: [], more: false, error: nil)
            return
        }
        try? await Task.sleep(for: .milliseconds(150))
        if Task.isCancelled { return }
        let what = OutputQuery(text: query, caseSensitive: matchCase, regex: regex)
        let result = await offMain { [output] in output.search(query: what, start: UInt32(from), end: UInt32(to)) }
        if Task.isCancelled { return }
        found = result
        // The newest output is the most interesting one.
        current = max(result.matches.count - 1, 0)
    }

    @ViewBuilder private func actions(_ to: Int) -> some View {
        if !commands.isEmpty {
            IconAction(.chevronUp, "Previous command", enabled: (only ?? commands.count) > 0) {
                only = max((only ?? commands.count) - 1, 0)
            }
            IconAction(.chevronDown, "Next command", enabled: only != nil) {
                if let only { self.only = only + 1 < commands.count ? only + 1 : nil }
            }
        }
        IconAction(.search, "Find", tint: searching ? goatty.accentText.c : goatty.muted.c) { searching.toggle() }
        IconAction(.ellipsis, "More") { menu = true }
            .dropdown($menu) {
                MenuItem(shown == nil ? "Copy everything" : "Copy output", .copy) {
                    let said = text(to)
                    copy(said)
                    onCopied("Copied \(said.count) characters")
                }
                MenuItem("Share", .upload) { share(text(to)) }
                MenuItem(wrap ? "Don't wrap long lines" : "Wrap long lines", .wrapText) { wrap.toggle() }
            }
    }

    private func text(_ to: Int) -> String { output.text(start: shown?.outputStart ?? 0, end: UInt32(to)) }

    private func header(_ command: String) -> some View {
        Text(verbatim: command).font(Font(font(false).withSize(14))).foregroundStyle(goatty.text.c).lineLimit(1)
            .padding(.horizontal, 14).padding(.vertical, 10).frame(maxWidth: .infinity, alignment: .leading)
            .plate(goatty.card.c).accessibilityLabel("Command: \(command)")
    }

    private func listing(_ from: Int, _ to: Int) -> some View {
        let plain = font(false)
        let bold = font(true)
        let byLine = Dictionary(grouping: found.matches, by: { $0.line })
        let hot: OutputMatch? = found.matches.indices.contains(current) ? found.matches[current] : nil
        // What a line is higher than its font.
        let extra = max(0, fontSize * 1.3 - plain.lineHeight)
        return GeometryReader { g in
            ScrollViewReader { proxy in
                ScrollView(wrap ? Axis.Set.vertical : [.vertical, .horizontal]) {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(from..<to, id: \.self) { n in
                            let line = output.lines(start: UInt32(n), count: 1).first
                            Text(styled(line, byLine[UInt32(n)] ?? [], hot, plain, bold))
                                .lineSpacing(extra).padding(.vertical, extra / 2)
                                .fixedSize(horizontal: !wrap, vertical: true)
                                .background(line?.prompt == true ? goatty.surface.c : .clear)
                                .frame(maxWidth: wrap ? .infinity : nil, alignment: .leading)
                        }
                    }
                    .textSelection(.enabled)
                    .frame(minWidth: g.size.width, minHeight: wrap ? nil : g.size.height, alignment: .topLeading)
                }
                .onAppear {
                    // Everything is read from its end.
                    if only == nil && (find ?? "").isEmpty { DispatchQueue.main.async { proxy.scrollTo(to - 1, anchor: .bottomLeading) } }
                }
                .onChange(of: only) { proxy.scrollTo(range.from, anchor: .topLeading) }
                .onChange(of: Spot(current: current, found: found)) {
                    guard found.matches.indices.contains(current) else { return }
                    proxy.scrollTo(max(range.from, Int(found.matches[current].line) - 4), anchor: .topLeading)
                }
            }
        }
    }
}

// How a span is drawn, as bits of its style.
private let BOLD: UInt32 = 1
private let ITALIC: UInt32 = 2
private let UNDERLINES: UInt32 = 4 | 8
private let STRIKE: UInt32 = 16

private func slanted(_ font: UIFont) -> UIFont {
    let traits = font.fontDescriptor.symbolicTraits.union(.traitItalic)
    guard let descriptor = font.fontDescriptor.withSymbolicTraits(traits) else { return font }
    return UIFont(descriptor: descriptor, size: font.pointSize)
}

/// A line with its colors and what was found in it. Places count in UTF-16.
@MainActor private func styled(_ line: OutputLine?, _ matches: [OutputMatch], _ hot: OutputMatch?, _ plain: UIFont, _ bold: UIFont) -> AttributedString {
    let units = Array((line?.text ?? "").utf16)
    guard let line, !units.isEmpty else {
        var empty = AttributedString(" ")
        empty.font = Font(plain)
        return empty
    }
    let count = units.count
    // Where anything begins or ends.
    var cuts: Set<Int> = [0, count]
    for span in line.spans {
        cuts.insert(min(Int(span.start), count))
        cuts.insert(min(Int(span.end), count))
    }
    for match in matches {
        cuts.insert(min(Int(match.start), count))
        cuts.insert(min(Int(match.end), count))
    }
    let places = cuts.sorted()
    var all = AttributedString()
    for (from, to) in zip(places, places.dropFirst()) {
        var front: Color = goatty.text.c
        var back: Color?
        var bits: UInt32 = 0
        for span in line.spans where Int(span.start) <= from && Int(span.end) >= to {
            front = span.fg.c
            back = span.bg?.c
            bits |= span.style
        }
        for match in matches where Int(match.start) <= from && Int(match.end) >= to {
            if match == hot {
                front = goatty.onAccent.c
                back = goatty.accent.c
            } else {
                back = goatty.accentSoft.c
            }
        }
        var part = AttributedString(String(decoding: units[from..<to], as: UTF16.self))
        var font = bits & BOLD != 0 ? bold : plain
        if bits & ITALIC != 0 { font = slanted(font) }
        part.font = Font(font)
        part.foregroundColor = front
        part.backgroundColor = back
        if bits & UNDERLINES != 0 { part.underlineStyle = Text.LineStyle.single }
        if bits & STRIKE != 0 { part.strikethroughStyle = Text.LineStyle.single }
        all.append(part)
    }
    return all
}

private struct OutputSearch: View {
    @Binding var query: String
    let matchCase: Bool
    let regex: Bool
    let found: OutputMatches
    let current: Int
    let onCase: () -> Void
    let onRegex: () -> Void
    let onMove: (Int) -> Void
    @FocusState private var focused: Bool

    private var says: String {
        if let error = found.error { return error }
        if query.isEmpty { return "" }
        if found.matches.isEmpty { return "Nothing found" }
        let more = found.more ? "+" : ""
        return "\(current + 1) of \(found.matches.count)" + more
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            if !says.isEmpty {
                Text(says).style(.bodySmall, found.error != nil ? goatty.dangerTone.front : goatty.muted.c).padding(.leading, 4)
            }
            HStack(spacing: 0) {
                field
                IconAction(.chevronUp, "Previous match", enabled: !found.matches.isEmpty) { onMove(-1) }
                IconAction(.chevronDown, "Next match", enabled: !found.matches.isEmpty) { onMove(1) }
            }
        }
        .onAppear { if query.isEmpty { DispatchQueue.main.async { focused = true } } }
        .onChange(of: says) { UIAccessibility.post(notification: .announcement, argument: says) }
    }

    private var field: some View {
        HStack(spacing: 0) {
            TextField("", text: $query, prompt: Text("Find").foregroundStyle(goatty.faint.c))
                .style(.bodyLarge, goatty.text.c).tint(goatty.accent.c)
                .textInputAutocapitalization(.never).autocorrectionDisabled().submitLabel(.search)
                .focused($focused)
                .onSubmit {
                    onMove(-1)
                    // The keyboard stays for the next one.
                    DispatchQueue.main.async { focused = true }
                }
                .accessibilityLabel("Find")
            IconAction(.caseSensitive, "Match case", tint: matchCase ? goatty.accentText.c : goatty.faint.c, action: onCase)
            IconAction(.regex, "Regular expression", tint: regex ? goatty.accentText.c : goatty.faint.c, action: onRegex)
        }
        .padding(.leading, 12).frame(minHeight: 48).plate(goatty.inputBg.c, Round.small)
        .overlay {
            RoundedRectangle(cornerRadius: Round.small, style: .continuous).strokeBorder(focused ? goatty.accent.c : goatty.border.c, lineWidth: focused ? 2 : 1)
                .allowsHitTesting(false)
        }
    }
}
