import SwiftUI

private extension String {
    /// Nil if there's nothing to read in it.
    var unlessBlank: String? { trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : self }
}

struct PromptScreen: View {
    let state: AppState
    /// The prompt as the settings have it now, drawn by the core.
    @State private var prompt: PromptSetup?

    init(state: AppState) { self.state = state }

    var body: some View {
        let setup = rememberSetup(state).1
        let p = prompt
        let lines = p?.picture ?? []
        // What one changes stays in sight.
        let above: (() -> Picture)? = lines.isEmpty ? nil : { Picture(lines: lines) }
        HostPage(state: state, title: "Prompt", top: above, about: ["prompt."]) { s in
            if !s.config.managed {
                BodyText("Your shell brings its own prompt. Switch on goatty's setup on the Shell page to choose one here.", goatty.muted.c)
            } else if let p {
                PromptPage(p: p, onParts: { state.go(.promptParts) }, onSet: { change(s.hostId, $0, $1) })
            }
        }
        .task(id: setup) {
            guard let host = setup?.hostId else { return }
            prompt = await offMain { [core = state.core] in core.app.prompt(host: host) }
        }
    }

    private func change(_ host: String, _ key: String, _ value: String) {
        state.edit({ [core = state.core] in try core.app.setPrompt(host: host, key: key, value: value) })
    }
}

struct PromptPage: View {
    let p: PromptSetup
    var onParts: () -> Void = {}
    var onSet: (String, String) -> Void = { _, _ in }

    var body: some View {
        RowGroup { PromptSetting(r: p.engine, onSet: onSet) }
        if !p.looks.isEmpty { looks }
        if !p.contents.isEmpty { contents }
        ForEach(p.sections.indices, id: \.self) { i in
            SectionTitle(p.sections[i].title)
            RowGroup {
                ForEach(p.sections[i].rows, id: \.key) { r in PromptSetting(r: r, onSet: onSet) }
            }
        }
        if ownConfig { BodyText("Change it in ~/.config/starship.toml on the host.", goatty.muted.c) }
    }

    private var ownConfig: Bool {
        if case .pick(let value, _) = p.engine.control { return value == "own" }
        return false
    }

    @ViewBuilder private var looks: some View {
        SectionTitle("Look")
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(alignment: .top, spacing: 10) {
                ForEach(p.looks, id: \.id) { l in LookCard(l: l) { onSet("look", l.id) } }
            }
        }
    }

    @ViewBuilder private var contents: some View {
        let chosen = p.contents.first { $0.chosen }
        let options: [Option<String>] = p.contents.map { Option($0.id, $0.label, $0.detail) }
        let all: [Option<String>] = chosen == nil ? options + [Option("", "Your choice")] : options
        SectionTitle("Content")
        RowGroup {
            ChoiceRow("Show", all, chosen: chosen?.id ?? "") { if !$0.isEmpty { onSet("content", $0) } }
            Item("Parts and their order", "What it shows, and where", icon: .sliders, onClick: onParts)
                .trailing { Leads() }
        }
    }
}

private struct PromptSetting: View {
    let r: PromptRow
    let onSet: (String, String) -> Void

    var body: some View {
        Aimed(title: r.label) { control }
    }

    @ViewBuilder private var control: some View {
        switch r.control {
        case .`switch`(let on):
            SwitchItem(r.label, r.detail.unlessBlank, on: on) { onSet(r.key, $0 ? "true" : "false") }
        case .pick(let value, let options):
            ChoiceRow(r.label, options.map { Option($0.value, $0.label, $0.detail.unlessBlank) }, chosen: value) { onSet(r.key, $0) }
        }
    }
}

private struct LookCard: View {
    let l: PromptLook
    let onPick: () -> Void

    var body: some View {
        Button(action: onPick) {
            VStack(alignment: .leading, spacing: 8) {
                PromptLines(lines: l.lines, most: 11)
                    .padding(8).frame(maxWidth: .infinity, minHeight: 62, alignment: .leading)
                    .plate(goatty.terminal[17].c, Round.small)
                label
            }
            .padding(10).frame(width: 290).plate(goatty.card.c, Round.large)
            .overlay { RoundedRectangle(cornerRadius: Round.large, style: .continuous).strokeBorder(l.chosen ? goatty.accent.c : goatty.border.c, lineWidth: l.chosen ? 2 : 1) }
            .contentShape(.round(Round.large))
        }
        .buttonStyle(.plain).hoverEffect(.highlight).accessibilityAddTraits(l.chosen ? .isSelected : [])
    }

    private var label: some View {
        HStack(spacing: 8) {
            VStack(alignment: .leading, spacing: 0) {
                Text(l.label).style(.titleSmall, l.chosen ? goatty.accentText.c : goatty.text.c)
                Text(l.detail).style(.bodySmall, goatty.muted.c).lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if l.chosen { Glyph(.check, size: 18, tint: goatty.accentText.c) }
        }
        .padding(.horizontal, 4)
    }
}

/// The prompt in a piece of terminal.
struct Picture: View {
    let lines: [PromptLine]

    var body: some View {
        PromptLines(lines: lines, most: 14, least: 12)
            .padding(.horizontal, 14).padding(.vertical, 12).frame(maxWidth: .infinity, alignment: .leading)
            .plate(goatty.terminal[17].c, Round.large)
            .overlay { RoundedRectangle(cornerRadius: Round.large, style: .continuous).strokeBorder(goatty.border.c, lineWidth: 1) }
    }
}

/// As large as `most`, or as small as the longest line needs. Smaller than `least` it scrolls sideways instead.
private struct PromptLines: View {
    let lines: [PromptLine]
    let most: CGFloat
    let least: CGFloat
    @State private var room: CGFloat = 0
    /// How much the phone's text size makes of one point.
    @ScaledMetric private var scale: CGFloat = 1

    init(lines: [PromptLine], most: CGFloat, least: CGFloat = 5) {
        self.lines = lines
        self.most = most
        self.least = least
    }

    /// Something in them stretches.
    private var stretches: Bool { lines.contains { l in l.spans.contains { $0.fill } } }

    /// In cells; what stretches counts as one.
    private func length(_ line: PromptLine) -> Int {
        var n = 0
        for s in line.spans { n += s.fill ? 1 : s.text.unicodeScalars.count }
        return n
    }

    private var size: CGFloat {
        let lengths: [Int] = lines.map { length($0) }
        let longest = max(1, lengths.max() ?? 1)
        // A cell of the font is six tenths as wide as it's high.
        let fits = room / (CGFloat(longest) * 0.605)
        let low: CGFloat = (stretches ? 5 : least) * scale
        return min(max(fits, low), most * scale)
    }

    var body: some View {
        let points = size
        Group {
            if stretches {
                column(points)
            } else {
                ScrollView(.horizontal, showsIndicators: false) { column(points) }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .measure { room = $0.width }
        .accessibilityHidden(true)
    }

    private func column(_ size: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(lines.indices, id: \.self) { i in line(lines[i], size) }
        }
    }

    /// Pieces with something that stretches between them.
    private enum Piece {
        case text([PromptSpan])
        case fill(PromptSpan)
    }

    private func pieces(_ line: PromptLine) -> [Piece] {
        var all: [Piece] = []
        var run: [PromptSpan] = []
        for s in line.spans {
            if !s.fill {
                run.append(s)
                continue
            }
            if !run.isEmpty { all.append(.text(run)) }
            run = []
            all.append(.fill(s))
        }
        if !run.isEmpty { all.append(.text(run)) }
        return all
    }

    private func line(_ line: PromptLine, _ size: CGFloat) -> some View {
        let all = pieces(line)
        return HStack(spacing: 0) {
            ForEach(all.indices, id: \.self) { i in piece(all[i], size) }
        }
        .frame(maxWidth: stretches ? .infinity : nil, alignment: .leading)
        .frame(height: size * 1.32)
    }

    @ViewBuilder private func piece(_ piece: Piece, _ size: CGFloat) -> some View {
        switch piece {
        case .text(let spans):
            Text(styled(spans, size)).lineLimit(1).fixedSize()
        case .fill(let s):
            Color.clear.frame(maxWidth: .infinity).frame(height: size * 1.32)
                .overlay(alignment: .leading) {
                    Text(verbatim: String(repeating: s.text.isEmpty ? " " : s.text, count: 120))
                        .font(.custom("JetBrainsMonoNF-Regular", fixedSize: size)).foregroundStyle(s.color.c).lineLimit(1).fixedSize()
                }
                .clipped()
        }
    }

    private func styled(_ spans: [PromptSpan], _ size: CGFloat) -> AttributedString {
        var all = AttributedString()
        for s in spans {
            var part = AttributedString(s.text)
            part.foregroundColor = s.color.c
            if let back = s.background { part.backgroundColor = back.c }
            part.font = Font.custom(s.bold ? "JetBrainsMonoNF-Bold" : "JetBrainsMonoNF-Regular", fixedSize: size)
            all.append(part)
        }
        return all
    }
}

// ---- its parts ----

struct PromptPartsScreen: View {
    let state: AppState
    @State private var prompt: PromptSetup?

    init(state: AppState) { self.state = state }

    var body: some View {
        let setup = rememberSetup(state).1
        let p = prompt
        let lines = p?.picture ?? []
        let above: (() -> Picture)? = lines.isEmpty ? nil : { Picture(lines: lines) }
        HostPage(state: state, title: "Parts and their order", top: above, inner: true) { s in
            if let p {
                PromptPartsPage(p: p, aimed: state.aim.at) { change(s.hostId, $0, $1) }
            }
        }
        .task(id: setup) {
            guard let host = setup?.hostId else { return }
            prompt = await offMain { [core = state.core] in core.app.prompt(host: host) }
        }
    }

    private func change(_ host: String, _ key: String, _ value: String) {
        state.edit({ [core = state.core] in try core.app.setPrompt(host: host, key: key, value: value) })
    }
}

private struct ModuleGroup {
    let name: String
    var modules: [PromptModule]
}

struct PromptPartsPage: View {
    let p: PromptSetup
    /// The part the search leads to: its group is open.
    let aimed: String?
    let onSet: (String, String) -> Void
    @State private var open = ""

    init(p: PromptSetup, aimed: String? = nil, onSet: @escaping (String, String) -> Void = { _, _ in }) {
        self.p = p
        self.aimed = aimed
        self.onSet = onSet
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            side("On the left", p.left)
            side("On the right", p.right)
            hiddenParts
            SectionTitle("Where a folder is about them")
            folders
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onChange(of: aimed, initial: true) {
            if let m = p.modules.first(where: { !$0.everyday && $0.label == aimed }) { open = m.group }
        }
    }

    @ViewBuilder private func side(_ title: String, _ ids: [String]) -> some View {
        let some = ids.compactMap { id in p.modules.first { $0.id == id } }.filter { $0.on && $0.everyday }
        if !some.isEmpty {
            SectionTitle(title)
            RowGroup {
                ForEach(some.indices, id: \.self) { i in
                    Aimed(title: some[i].label) { PartRow(m: some[i], up: i > 0, down: i < some.count - 1, onSet: onSet) }
                }
            }
        }
    }

    @ViewBuilder private var hiddenParts: some View {
        let some = p.modules.filter { !$0.on && $0.everyday }
        if !some.isEmpty {
            SectionTitle("Hidden")
            RowGroup {
                ForEach(some, id: \.id) { m in
                    Aimed(title: m.label) { SwitchItem(m.label, m.sample, on: false) { _ in onSet("module.\(m.id)", "true") } }
                }
            }
        }
    }

    /// In the order in which each comes first.
    private var groups: [ModuleGroup] {
        var all: [ModuleGroup] = []
        for m in p.modules where !m.everyday {
            if let at = all.firstIndex(where: { $0.name == m.group }) {
                all[at].modules.append(m)
            } else {
                all.append(ModuleGroup(name: m.group, modules: [m]))
            }
        }
        return all
    }

    private var folders: some View {
        let all = groups
        return ForEach(all.indices, id: \.self) { i in group(all[i]) }
    }

    private func group(_ g: ModuleGroup) -> some View {
        let here = open == g.name
        let shown = g.modules.filter { $0.on }.count
        return RowGroup {
            Item(g.name, "\(shown) of \(g.modules.count) shown", onClick: { open = here ? "" : g.name })
                .trailing { Glyph(here ? .chevronUp : .chevronDown, size: 18, tint: goatty.faint.c) }
            if here {
                ForEach(g.modules, id: \.id) { m in
                    Aimed(title: m.label) { SwitchItem(m.label, m.sample, on: m.on) { onSet("module.\(m.id)", $0 ? "true" : "false") } }
                }
            }
        }
    }
}

private struct PartRow: View {
    let m: PromptModule
    let up: Bool
    let down: Bool
    let onSet: (String, String) -> Void
    @State private var menu = false

    init(m: PromptModule, up: Bool, down: Bool, onSet: @escaping (String, String) -> Void) {
        self.m = m
        self.up = up
        self.down = down
        self.onSet = onSet
    }

    var body: some View {
        Item(m.label, m.sample, onClick: { menu = true })
            .controls {
                if up {
                    IconAction(.chevronUp, "Move \(m.label) forward") { then("move", "up") }
                }
                IconAction(.ellipsis, "More for \(m.label)") { menu = true }
                    .dropdown($menu) { items }
            }
    }

    @ViewBuilder private var items: some View {
        if up { MenuItem("Further to the front", .chevronUp) { then("move", "up") } }
        if down { MenuItem("Further to the back", .chevronDown) { then("move", "down") } }
        if m.right {
            MenuItem("To the left side", .arrowLeft) { then("side", "left") }
        } else {
            MenuItem("To the right side", .arrowRight) { then("side", "right") }
        }
        if !m.fixed { MenuItem("Hide it", .eyeOff) { then("module", "false") } }
    }

    private func then(_ key: String, _ value: String) {
        onSet("\(key).\(m.id)", value)
    }
}
