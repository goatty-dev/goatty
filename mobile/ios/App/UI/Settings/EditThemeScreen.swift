import SwiftUI

@MainActor
struct EditThemeScreen: View {
    let state: AppState
    let id: String
    @State private var start: ThemeDraft?
    @State private var draft: ThemeDraft?

    init(state: AppState, id: String) {
        self.state = state
        self.id = id
    }

    var body: some View {
        ZStack {
            if let start, let draft {
                EditThemePage(
                    d: draft, changed: draft != start,
                    onBack: { state.back() },
                    onChange: { self.draft = $0 },
                    onShare: start.id.isEmpty ? nil : { export() },
                    onDelete: start.id.isEmpty ? nil : { delete() },
                    onSave: { save(draft) }
                )
            } else {
                Page("Change theme", onBack: { state.back() }) {}
            }
        }
        .task {
            guard draft == nil else { return }
            let made = try? await offMain { [core = state.core, id = self.id] in try core.app.themeDraft(id: id) }
            start = made
            draft = made
        }
    }

    private func export() {
        if let text = state.core.app.exportTheme(id: id) { share(text) }
    }

    private func delete() {
        state.run({ [core = state.core, id = self.id] in
            try core.app.deleteTheme(id: id)
            core.reread(.settings)
        }, done: { _ in state.back() })
    }

    private func save(_ draft: ThemeDraft) {
        state.run({ [core = state.core, id = self.id] in
            let made = try core.app.saveTheme(draft: draft)
            // One works on what one looks at.
            core.change { s in
                if !s.followSystem && s.theme == id {
                    s.theme = made
                } else if s.followSystem && s.themeLight == id {
                    s.themeLight = made
                } else if s.followSystem {
                    s.themeDark = made
                } else {
                    s.theme = made
                }
            }
        }, done: { _ in state.back() })
    }
}

@MainActor
struct EditThemePage: View {
    let d: ThemeDraft
    let changed: Bool
    let onBack: () -> Void
    let onChange: (ThemeDraft) -> Void
    let onShare: (() -> Void)?
    let onDelete: (() -> Void)?
    let onSave: () -> Void
    @State private var picking: Int?

    init(
        d: ThemeDraft, changed: Bool, onBack: @escaping () -> Void = {}, onChange: @escaping (ThemeDraft) -> Void = { _ in },
        onShare: (() -> Void)? = nil, onDelete: (() -> Void)? = nil, onSave: @escaping () -> Void = {}
    ) {
        self.d = d
        self.changed = changed
        self.onBack = onBack
        self.onChange = onChange
        self.onShare = onShare
        self.onDelete = onDelete
        self.onSave = onSave
    }

    private var named: Binding<String> {
        Binding(get: { d.name }, set: { name in
            var new = d
            new.name = name
            onChange(new)
        })
    }

    private var wrong: String? { d.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "Give it a name first" : nil }

    var body: some View {
        let slots = themeSlots(colors: d.colors)
        // Text and background first, then the 16 colors programs name.
        let terminal = slots.indices.filter { !isAnsi(slots[$0].label) }
        let programs = slots.indices.filter { isAnsi(slots[$0].label) }
        EditorPage(
            title: d.id.isEmpty ? "Your own theme" : "Change theme", changed: changed, wrong: wrong,
            onBack: onBack, onSave: onSave, onDelete: onDelete, name: d.name,
            actions: { if let onShare { IconAction(.upload, "Share", action: onShare) } }
        ) {
            ThemePicture(slots: slots)
            Field(named, "Name")
            group("Terminal", terminal, slots)
            group("Colors of programs", programs, slots)
        }
        .ask(of: $picking) { i in
            ColorDialog(title: slots[i].label, start: slots[i].color, onDismiss: { picking = nil }) { new in
                picking = nil
                take(i, new)
            }
        }
    }

    private func take(_ i: Int, _ color: UInt32) {
        var new = d
        if new.colors.indices.contains(i) { new.colors[i] = color }
        onChange(new)
    }

    @ViewBuilder private func group(_ title: String, _ list: [Int], _ slots: [ThemeSlot]) -> some View {
        if !list.isEmpty {
            SectionTitle(title)
            RowGroup {
                ForEach(list, id: \.self) { i in row(i, slots[i]) }
            }
        }
    }

    private func row(_ i: Int, _ slot: ThemeSlot) -> some View {
        Item(slot.label, slot.hardToRead ? "Hard to read" : nil, onClick: { picking = i })
            .leading {
                RoundedRectangle(cornerRadius: Round.small, style: .continuous).fill(slot.color.c).frame(width: 30, height: 30)
                    .overlay { RoundedRectangle(cornerRadius: Round.small, style: .continuous).strokeBorder(goatty.border.c, lineWidth: 1) }
            }
            .trailing {
                if slot.hardToRead { Glyph(.triangleAlert, size: 16, tint: goatty.warning.c) }
                Text(verbatim: slot.color.hexColor).style(.bodyMedium, goatty.muted.c, mono: true).padding(.trailing, 6)
            }
    }
}

private let ANSI_NAMES = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"]

private func isAnsi(_ label: String) -> Bool {
    let lower = label.lowercased()
    return ANSI_NAMES.contains { lower.contains($0) }
}

private extension UInt32 {
    var hexColor: String { String(format: "#%06x", self & 0xffffff) }
}

@MainActor
private struct ThemePicture: View {
    let slots: [ThemeSlot]

    private func of(_ name: String) -> Color? { slots.first { $0.label.lowercased() == name.lowercased() }?.color.c }

    var body: some View {
        let back: Color = of("Background") ?? goatty.terminal[17].c
        let text: Color = of("Foreground") ?? of("Text") ?? goatty.terminal[16].c
        let ansi: [Color] = slots.filter { isAnsi($0.label) }.map { $0.color.c }
        let color = { (i: Int) -> Color in ansi.indices.contains(i) ? ansi[i] : text }
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 0) {
                word("~/code ", color(4))
                word("cargo test", text)
            }
            HStack(spacing: 0) {
                word("ok ", color(2))
                word("12 passed ", text)
                word("1 failed", color(1))
            }
            ForEach(Array(stride(from: 0, to: ansi.count, by: 8)), id: \.self) { start in
                HStack(spacing: 5) {
                    ForEach(start..<min(start + 8, ansi.count), id: \.self) { i in
                        RoundedRectangle(cornerRadius: Round.extraSmall).fill(ansi[i]).frame(maxWidth: .infinity).frame(height: 14)
                    }
                }
            }
        }
        .padding(16).frame(maxWidth: .infinity, alignment: .leading)
        .background(back, in: .round(Round.large))
        .overlay { RoundedRectangle(cornerRadius: Round.large, style: .continuous).strokeBorder(goatty.border.c, lineWidth: 1) }
    }

    private func word(_ text: String, _ color: Color) -> some View {
        Text(verbatim: text).font(Style.bodyLarge.mono).foregroundStyle(color)
    }
}

/// A color by its hue, or as somebody wrote it down.
@MainActor
struct ColorDialog: View {
    let title: String
    let start: UInt32
    let onDismiss: () -> Void
    let onPick: (UInt32) -> Void
    @State private var picked: UInt32?

    init(title: String, start: UInt32, onDismiss: @escaping () -> Void, onPick: @escaping (UInt32) -> Void) {
        self.title = title
        self.start = start
        self.onDismiss = onDismiss
        self.onPick = onPick
        _picked = State(initialValue: start)
    }

    var body: some View {
        Ask(title, confirm: "Use it", enabled: picked != nil, onConfirm: { if let picked { onPick(picked) } }, onDismiss: onDismiss) {
            ColorBars(start: start) { picked = $0 }
        }
    }
}

/// Hue, strength and brightness of a color, each from 0 to 1.
@MainActor private func hsv(_ c: UInt32) -> (h: Double, s: Double, v: Double) {
    var (h, s, v, a) = (CGFloat(0), CGFloat(0), CGFloat(0), CGFloat(0))
    (c | 0xff000000).ui.getHue(&h, saturation: &s, brightness: &v, alpha: &a)
    return (Double(h), Double(s), Double(v))
}

/// Slid or written. `onChange` gets nothing while what's written isn't a color.
@MainActor
struct ColorBars: View {
    let start: UInt32
    let onChange: (UInt32?) -> Void
    @State private var hue: Double
    @State private var full: Double
    @State private var light: Double
    @State private var text: String

    init(start: UInt32, onChange: @escaping (UInt32?) -> Void) {
        self.start = start
        self.onChange = onChange
        let c = hsv(start)
        _hue = State(initialValue: c.h)
        _full = State(initialValue: c.s)
        _light = State(initialValue: c.v)
        _text = State(initialValue: start.hexColor)
    }

    private var now: UInt32 { UInt32(Color(hue: hue, saturation: full, brightness: light)) | 0xff000000 }

    private func take(_ c: UInt32) {
        let new = hsv(c)
        // Gray has no hue: the last one stays.
        if new.s > 0 { hue = new.h }
        full = new.s
        light = new.v
    }

    private func slid(_ change: () -> Void) {
        if let typed = parseColor(text: text), typed & 0xffffff != now & 0xffffff { take(typed) }
        change()
        text = now.hexColor
        onChange(now)
    }

    private func written(_ new: String) {
        text = new
        let c = parseColor(text: new)
        onChange(c)
        // Three or four digits may be the start of six: the bars wait.
        var digits = new.trimmingCharacters(in: .whitespacesAndNewlines)
        if digits.hasPrefix("#") { digits.removeFirst() }
        if let c, digits.count >= 6 { take(c) }
    }

    private var hues: [Color] { (0..<7).map { Color(hue: Double($0 % 6) / 6, saturation: 1, brightness: 1) } }

    var body: some View {
        let typed = parseColor(text: text)
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 0) {
                start.c
                (typed ?? now).c
            }
            .frame(height: 56).clipShape(.round(Round.medium))
            ColorBar(name: "Hue", at: hue, colors: hues) { v in slid { hue = v } }
            ColorBar(name: "Strength", at: full, colors: [Color(hue: hue, saturation: 0, brightness: light), Color(hue: hue, saturation: 1, brightness: light)]) { v in slid { full = v } }
            ColorBar(name: "Brightness", at: light, colors: [Color.black, Color(hue: hue, saturation: full, brightness: 1)]) { v in slid { light = v } }
            Field(Binding(get: { text }, set: { written($0) }), "Written", placeholder: "#89b4fa", error: typed == nil ? "Not a color" : nil, mono: true)
        }
    }
}

@MainActor
private struct ColorBar: View {
    let name: String
    let at: Double
    let colors: [Color]
    let onChange: (Double) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(name).style(.bodySmall, goatty.muted.c).accessibilityHidden(true)
            GeometryReader { g in track(g.size.width) }
                .frame(height: 44)
                .accessibilityElement()
                .accessibilityLabel(name)
                .accessibilityValue("\(Int((at * 100).rounded())) percent")
                .accessibilityAdjustableAction { direction in
                    switch direction {
                    case .increment: onChange(min(1, at + 0.05))
                    case .decrement: onChange(max(0, at - 0.05))
                    @unknown default: break
                    }
                }
        }
    }

    private func track(_ width: CGFloat) -> some View {
        let way = max(1, width - 8)
        return ZStack(alignment: .leading) {
            LinearGradient(colors: colors, startPoint: .leading, endPoint: .trailing).frame(height: 12).clipShape(.round(Round.small))
            RoundedRectangle(cornerRadius: Round.small).fill(goatty.text.c).frame(width: 8, height: 28).offset(x: CGFloat(at) * way)
        }
        .frame(maxHeight: .infinity).contentShape(.rect)
        .gesture(DragGesture(minimumDistance: 0).onChanged { drag in
            onChange(Double(min(1, max(0, (drag.location.x - 4) / way))))
        })
    }
}
