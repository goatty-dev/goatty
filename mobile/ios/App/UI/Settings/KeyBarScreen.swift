import SwiftUI

/// A row of the bar, wherever it is.
struct RowAt: Hashable {
    let part: KeyPart
    let index: Int
}

enum KeyPart { case always, more, program }

extension KeyLayout {
    func keysAt(_ at: RowAt) -> [BarKey] {
        switch at.part {
        case .always: rows.indices.contains(at.index) ? rows[at.index].keys : []
        case .more: more.indices.contains(at.index) ? more[at.index].keys : []
        case .program: programs.indices.contains(at.index) ? programs[at.index].keys : []
        }
    }

    func with(_ at: RowAt, keys: [BarKey]) -> KeyLayout {
        var new = self
        switch at.part {
        case .always: if new.rows.indices.contains(at.index) { new.rows[at.index] = KeyRow(keys: keys) }
        case .more: if new.more.indices.contains(at.index) { new.more[at.index] = KeyRow(keys: keys) }
        case .program: if new.programs.indices.contains(at.index) { new.programs[at.index].keys = keys }
        }
        return new
    }

    func without(_ at: RowAt) -> KeyLayout {
        var new = self
        switch at.part {
        case .always: if new.rows.indices.contains(at.index) { new.rows.remove(at: at.index) }
        case .more: if new.more.indices.contains(at.index) { new.more.remove(at: at.index) }
        case .program: if new.programs.indices.contains(at.index) { new.programs.remove(at: at.index) }
        }
        return new
    }

    func places() -> [(RowAt, String)] {
        var all: [(RowAt, String)] = []
        for i in rows.indices { all.append((RowAt(part: .always, index: i), "Row \(i + 1)")) }
        for i in more.indices { all.append((RowAt(part: .more, index: i), "Under More, row \(i + 1)")) }
        for i in programs.indices { all.append((RowAt(part: .program, index: i), "In \(programs[i].programs.joined(separator: ", "))")) }
        return all
    }
}

extension Array {
    func moved(_ from: Int, to: Int) -> [Element] {
        var new = self
        guard new.indices.contains(from) else { return new }
        let element = new.remove(at: from)
        new.insert(element, at: Swift.min(Swift.max(to, 0), new.count))
        return new
    }
}

private struct EditedKey {
    let row: RowAt
    let index: Int?
    let key: BarKey
}

/// The programs of a row are asked for. Nil: of a new one.
private struct Naming {
    let index: Int?
    let start: String
}

private enum KeyKind: CaseIterable, Hashable {
    case key, text, modifier, arrows, snippet, command, app

    var label: String {
        switch self {
        case .key: "A key"
        case .text: "Text"
        case .modifier: "A modifier for the next key"
        case .arrows: "The arrow stick"
        case .snippet: "A snippet"
        case .command: "A command"
        case .app: "An action in goatty"
        }
    }
}

/// `snippet` of `snippet.a.b`, nothing of what has no dot.
private func family(_ action: String) -> String {
    guard let dot = action.firstIndex(of: ".") else { return "" }
    return String(action[..<dot])
}

private extension Modifier {
    var keyName: String {
        switch self {
        case .ctrl: "Ctrl"
        case .alt: "Alt"
        case .shift: "Shift"
        case .logo: "Logo"
        }
    }
}

private extension KeyAction {
    func words() -> String {
        switch self {
        case .key(let key): return key
        case .text(let text): return text.replacingOccurrences(of: "\u{1b}", with: "Esc ").replacingOccurrences(of: "\n", with: " Enter")
        case .modifier(let modifier): return "holds \(modifier.keyName.lowercased())"
        case .arrows: return "arrow stick"
        case .app(let action):
            switch family(action) {
            case "snippet": return "a snippet"
            case "custom", "plugin": return "a command"
            default: return action.replacingOccurrences(of: "_", with: " ")
            }
        }
    }

    var kind: KeyKind {
        switch self {
        case .key: return .key
        case .text: return .text
        case .modifier: return .modifier
        case .arrows: return .arrows
        case .app(let action):
            switch family(action) {
            case "snippet": return .snippet
            case "custom", "plugin": return .command
            default: return .app
            }
        }
    }

    /// Texts are edited with `\e` for Escape and line breaks as Enter.
    var value: String {
        switch self {
        case .key(let key): key
        case .text(let text): text.replacingOccurrences(of: "\u{1b}", with: "\\e")
        default: ""
        }
    }
}

private func nothing(_ text: String) -> Bool { text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

@MainActor
struct KeyBarScreen: View {
    let state: AppState
    @State private var editing: EditedKey?
    @State private var naming: Naming?
    @State private var resetting = false
    @State private var importing = false
    @State private var menu = false

    init(state: AppState) { self.state = state }

    private var layout: KeyLayout { state.core.keyLayout }

    var body: some View {
        ZStack {
            if let e = editing {
                editor(e).wayBack { editing = nil }
            } else {
                list
            }
        }
        .task(id: state.setupHost) {
            guard let host = state.setupHost else { return }
            state.edit({ [core = state.core] in core.app.loadSetup(host: host) })
        }
    }

    private func save(_ new: KeyLayout) {
        state.run({ [core = state.core] in
            try core.app.setKeyLayout(layout: new)
            core.reread(.settings)
        })
    }

    /// What a key can do besides typing.
    private var actions: [KeyKind: [AppDescription]] {
        let app = state.core.app
        let host = state.setupHost
        let setup = host.flatMap { state.core.setups[$0] }
        let snippets = (setup?.snippets ?? []).filter { $0.enabled }.map { AppDescription(action: "snippet.\($0.plugin).\($0.id)", label: $0.title) }
        let commands = app.commands(host: host, pane: nil).map { AppDescription(action: $0.action, label: $0.title) }
        return [.app: app.appActions(), .snippet: snippets, .command: commands]
    }

    private func editor(_ e: EditedKey) -> some View {
        let app = state.core.app
        return EditKey(
            old: e.key, new: e.index == nil, row: e.row, places: layout.places(), actions: actions, isChord: { app.isChord(chord: $0) },
            onBack: { editing = nil },
            onDelete: { delete(e) },
            onSave: { key, to in put(e, key, to) }
        )
    }

    private func delete(_ e: EditedKey) {
        editing = nil
        var keys = layout.keysAt(e.row)
        if let i = e.index, keys.indices.contains(i) { keys.remove(at: i) }
        save(layout.with(e.row, keys: keys))
    }

    private func put(_ e: EditedKey, _ key: BarKey, _ to: RowAt) {
        editing = nil
        var here = layout.keysAt(e.row)
        guard let i = e.index, here.indices.contains(i) else {
            return save(layout.with(to, keys: layout.keysAt(to) + [key]))
        }
        if to == e.row {
            here[i] = key
            save(layout.with(e.row, keys: here))
        } else {
            here.remove(at: i)
            let without = layout.with(e.row, keys: here)
            save(without.with(to, keys: without.keysAt(to) + [key]))
        }
    }

    private var list: some View {
        Page("Keys and rows", onBack: { state.back() }) {
            BodyText("Tap a key to change it. Drag its handle to move it.", goatty.muted.c)
            rows
            addRows
        }
        .actions {
            IconAction(.ellipsis, "More") { menu = true }
                .dropdown($menu) {
                    MenuItem("Share layout", .upload) { share(state.core.app.exportKeyLayout()) }
                    MenuItem("Import layout", .download) { importing = true }
                    MenuItem("Reset layout", .rotateCcw) { resetting = true }
                }
        }
        .bottom { preview }
        .ask($resetting) {
            Ask(
                "Reset the layout?", confirm: "Reset", danger: true,
                onConfirm: {
                    resetting = false
                    save(state.core.app.defaultKeyLayout())
                },
                onDismiss: { resetting = false }
            ) { BodyText("Your changes to the key bar are lost.") }
        }
        .ask($importing) { ImportLayout(state: state) { importing = false } }
        .ask(of: $naming) { n in
            ProgramsDialog(isNew: n.index == nil, start: n.start, onDismiss: { naming = nil }) { names in
                naming = nil
                name(n.index, names)
            }
        }
    }

    private func name(_ index: Int?, _ names: [String]) {
        var new = layout
        if let index {
            if new.programs.indices.contains(index) { new.programs[index].programs = names }
        } else {
            new.programs.append(ProgramRow(programs: names, keys: []))
        }
        save(new)
    }

    private var preview: some View {
        KeyBar(
            layout: layout, program: nil, modifiers: ModifierStates(ctrl: .off, alt: .off, shift: .off, logo: .off), settings: state.core.settings,
            onKey: { _, _ in }, onModifier: { _, _, _ in }, startOpen: false
        )
        .background(goatty.sidebar.c, in: .round(Round.medium))
    }

    private var rows: some View {
        let places = layout.places()
        return ForEach(places.indices, id: \.self) { i in
            title(places[i].0, places[i].1)
            group(places[i].0)
        }
    }

    private func title(_ at: RowAt, _ text: String) -> some View {
        SectionTitle(text) {
            if at.part == .program {
                IconAction(.pencil, "Change the programs") {
                    naming = Naming(index: at.index, start: layout.programs[at.index].programs.joined(separator: ", "))
                }
            }
            if !(at.part == .always && layout.rows.count == 1) {
                IconAction(.trash, "Remove this row") { save(layout.without(at)) }
            }
        }
    }

    private func group(_ at: RowAt) -> some View {
        RowGroup {
            Reorder(
                keys: layout.keysAt(at),
                onMove: { from, to in save(layout.with(at, keys: layout.keysAt(at).moved(from, to: to))) },
                onEdit: { i, k in editing = EditedKey(row: at, index: i, key: k) }
            )
            Button {
                editing = EditedKey(row: at, index: nil, key: BarKey(label: "", action: .key(key: ""), variants: []))
            } label: {
                HStack(spacing: 12) {
                    Glyph(.plus, size: 18, tint: goatty.accentText.c)
                    Text("Add a key").style(.bodyLarge, goatty.accentText.c)
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 16).frame(height: 48).contentShape(.rect)
            }
            .buttonStyle(Pressed()).tile()
        }
    }

    @ViewBuilder private var addRows: some View {
        SectionTitle("Add a row")
        VStack(spacing: 8) {
            QuietButton("Always shown", .plus, wide: true) {
                var new = layout
                new.rows.append(KeyRow(keys: []))
                save(new)
            }
            QuietButton("Under More", .ellipsis, wide: true) {
                var new = layout
                new.more.append(KeyRow(keys: []))
                save(new)
            }
            QuietButton("For one program", .squareTerminal, wide: true) { naming = Naming(index: nil, start: "") }
        }
    }
}

@MainActor
private struct ImportLayout: View {
    let state: AppState
    let onDone: () -> Void
    @State private var text = ""
    @State private var error: String?

    init(state: AppState, onDone: @escaping () -> Void) {
        self.state = state
        self.onDone = onDone
    }

    var body: some View {
        Ask("Import a layout", confirm: "Import", enabled: !nothing(text), onConfirm: { take() }, onDismiss: onDone) {
            Field(
                Binding(get: { text }, set: { new in
                    text = new
                    error = nil
                }),
                "Layout", hint: "Paste a shared layout here.", error: error, lines: 5, mono: true
            )
        }
    }

    private func take() {
        state.run({ [core = state.core, text = self.text] in
            let layout = try core.app.parseKeyLayout(text: text)
            try core.app.setKeyLayout(layout: layout)
            core.reread(.settings)
        }, done: { _ in onDone() }, failed: { error = $0.words })
    }
}

@MainActor
private struct ProgramsDialog: View {
    let isNew: Bool
    let onDismiss: () -> Void
    let onSave: ([String]) -> Void
    @State private var text: String

    init(isNew: Bool, start: String, onDismiss: @escaping () -> Void, onSave: @escaping ([String]) -> Void) {
        self.isNew = isNew
        self.onDismiss = onDismiss
        self.onSave = onSave
        _text = State(initialValue: start)
    }

    private var names: [String] {
        text.split(whereSeparator: { $0 == "," || $0 == " " })
            .map { String($0).trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
    }

    var body: some View {
        Ask(isNew ? "Keys for a program" : "Programs", confirm: "Save", enabled: !nothing(text), onConfirm: { onSave(names) }, onDismiss: onDismiss) {
            Field($text, "Programs", placeholder: "htop, lazygit", hint: "The row shows up while one of them is in front.", kind: .code)
        }
    }
}

/// From the top of a row to the top of the next one.
private let KEY_STEP: CGFloat = 50

private struct Pulled: Equatable {
    let index: Int
    let by: CGFloat
}

/// Keys below each other, to be pulled into another order.
@MainActor
private struct Reorder: View {
    let keys: [BarKey]
    let onMove: (Int, Int) -> Void
    let onEdit: (Int, BarKey) -> Void
    @GestureState private var drag: Pulled? = nil
    /// The order after a key was let go, until the new layout is there.
    @State private var dropped: [BarKey]?

    init(keys: [BarKey], onMove: @escaping (Int, Int) -> Void, onEdit: @escaping (Int, BarKey) -> Void) {
        self.keys = keys
        self.onMove = onMove
        self.onEdit = onEdit
    }

    var body: some View {
        let shown = dropped ?? keys
        VStack(spacing: 2) {
            ForEach(shown.indices, id: \.self) { i in row(i, shown[i], shown.count) }
        }
        .onChange(of: keys) { dropped = nil }
        .onChange(of: drag?.index) { if drag != nil { UIImpactFeedbackGenerator(style: .medium).impactOccurred() } }
    }

    private func target(_ from: Int, _ by: CGFloat, _ count: Int) -> Int {
        min(max(from + Int((by / KEY_STEP).rounded()), 0), count - 1)
    }

    /// The others make room.
    private func shift(_ i: Int, _ count: Int) -> CGFloat {
        guard let drag else { return 0 }
        if i == drag.index { return drag.by }
        let to = target(drag.index, drag.by, count)
        if i > drag.index && i <= to { return -KEY_STEP }
        if i >= to && i < drag.index { return KEY_STEP }
        return 0
    }

    private func drop(_ from: Int, _ by: CGFloat) {
        let shown = dropped ?? keys
        let to = target(from, by, shown.count)
        guard to != from else { return }
        dropped = shown.moved(from, to: to)
        onMove(from, to)
    }

    private func pull(_ i: Int) -> some Gesture {
        LongPressGesture(minimumDuration: 0.2)
            .sequenced(before: DragGesture(minimumDistance: 0, coordinateSpace: .global))
            .updating($drag) { value, held, _ in
                if case .second(true, let moved) = value { held = Pulled(index: i, by: moved?.translation.height ?? 0) }
            }
            .onEnded { value in
                if case .second(true, let moved?) = value { drop(i, moved.translation.height) }
            }
    }

    private func row(_ i: Int, _ k: BarKey, _ count: Int) -> some View {
        let held = drag?.index == i
        let by = shift(i, count)
        return HStack(spacing: 0) {
            Button { onEdit(i, k) } label: { face(k) }
                .buttonStyle(.plain)
                .accessibilityActions { moves(i, count) }
            Glyph(.menu, size: 18, tint: goatty.faint.c).frame(width: 48, height: 48).contentShape(.rect)
                .gesture(pull(i))
                .accessibilityElement().accessibilityLabel("Move \(k.label)")
                .accessibilityActions { moves(i, count) }
        }
        .padding(.leading, 16).frame(height: 48)
        .background(held ? goatty.surfaceHover.c : goatty.card.c, in: .round(4))
        .offset(y: by)
        .zIndex(held ? 1 : 0)
        .animation(held || drag == nil ? nil : .easeOut(duration: 0.15), value: by)
    }

    @ViewBuilder private func moves(_ i: Int, _ count: Int) -> some View {
        if i > 0 { Button("Move up") { onMove(i, i - 1) } }
        if i < count - 1 { Button("Move down") { onMove(i, i + 1) } }
    }

    private func face(_ k: BarKey) -> some View {
        let does = ([k.action.words()] + k.variants.map { $0.label }).joined(separator: "  ")
        return HStack(spacing: 12) {
            if let icon = k.icon() { Glyph(icon, size: 18, tint: goatty.text.c) }
            Text(verbatim: nothing(k.label) ? k.action.words() : k.label).style(.bodyLarge, goatty.text.c).lineLimit(1)
            Text(verbatim: does).style(.bodySmall, goatty.muted.c).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(maxHeight: .infinity).contentShape(.rect)
    }
}

@MainActor
private struct EditKey: View {
    let old: BarKey
    let new: Bool
    let places: [(RowAt, String)]
    let actions: [KeyKind: [AppDescription]]
    let isChord: (String) -> Bool
    let onBack: () -> Void
    let onDelete: () -> Void
    let onSave: (BarKey, RowAt) -> Void
    @State private var label: String
    @State private var kind: KeyKind
    @State private var value: String
    @State private var holds: Modifier
    @State private var action: String
    @State private var variants: [KeyVariant]
    @State private var to: RowAt

    init(
        old: BarKey, new: Bool, row: RowAt, places: [(RowAt, String)], actions: [KeyKind: [AppDescription]], isChord: @escaping (String) -> Bool,
        onBack: @escaping () -> Void, onDelete: @escaping () -> Void, onSave: @escaping (BarKey, RowAt) -> Void
    ) {
        self.old = old
        self.new = new
        self.places = places
        self.actions = actions
        self.isChord = isChord
        self.onBack = onBack
        self.onDelete = onDelete
        self.onSave = onSave
        var held = Modifier.ctrl
        var app = ""
        if case .modifier(let m) = old.action { held = m }
        if case .app(let a) = old.action { app = a }
        _label = State(initialValue: old.label)
        _kind = State(initialValue: old.action.kind)
        _value = State(initialValue: old.action.value)
        _holds = State(initialValue: held)
        _action = State(initialValue: app)
        _variants = State(initialValue: old.variants)
        _to = State(initialValue: row)
    }

    /// One of another host is kept as it is.
    private var offered: [AppDescription] {
        let known = actions[kind] ?? []
        if action.isEmpty || known.contains(where: { $0.action == action }) { return known }
        return known + [AppDescription(action: action, label: old.label)]
    }

    private var chordOk: Bool { kind != .key || isChord(value) }

    private var made: KeyAction {
        switch kind {
        case .key: .key(key: value.trimmingCharacters(in: .whitespacesAndNewlines))
        case .text: .text(text: value.replacingOccurrences(of: "\\e", with: "\u{1b}"))
        case .modifier: .modifier(modifier: holds)
        case .arrows: .arrows
        case .app, .snippet, .command: .app(action: action)
        }
    }

    private var fallback: String {
        switch kind {
        case .key: return value
        case .text: return String(value.prefix(8))
        case .modifier: return holds.keyName
        case .arrows: return "Arrows"
        case .app: return offered.first { $0.action == action }?.label ?? ""
        case .snippet, .command:
            let name = offered.first { $0.action == action }?.label ?? ""
            return String(name.prefix(14)).trimmingCharacters(in: .whitespacesAndNewlines)
        }
    }

    private var fine: Bool {
        if !chordOk { return false }
        if kind == .text && value.isEmpty { return false }
        if case .app = made, action.isEmpty { return false }
        return variants.allSatisfy { v in
            if case .key(let key) = v.action { return isChord(key) }
            return true
        }
    }

    private func done() {
        let held = variants.map { v in KeyVariant(label: nothing(v.label) ? v.action.value : v.label, action: v.action) }
        onSave(BarKey(label: nothing(label) ? fallback : label, action: made, variants: held), to)
    }

    var body: some View {
        Page(new ? "New key" : "Change a key", onBack: onBack) {
            kinds
            what
            Field($label, "Label", placeholder: fallback.isEmpty ? nil : fallback)
            RowGroup {
                ChoiceRow("Where", places.map { Option($0.0, $0.1) }, chosen: to) { to = $0 }
            }
            if kind != .modifier && kind != .arrows { whenHeld }
        }
        .actions { if !new { IconAction(.trash, "Delete", action: onDelete) } }
        .bottom { PrimaryButton("Save", .save, wide: true, enabled: fine) { done() } }
    }

    private var kinds: some View {
        let offers = KeyKind.allCases.filter { $0 == kind || actions[$0]?.isEmpty != true }
        return RowGroup {
            ChoiceRow("It does", offers.map { Option($0, $0.label) }, chosen: kind) { pick($0) }
        }
    }

    private func pick(_ new: KeyKind) {
        if new != kind {
            value = ""
            action = actions[new]?.first?.action ?? ""
        }
        kind = new
    }

    @ViewBuilder private var what: some View {
        switch kind {
        case .key:
            Field(
                $value, "Key", placeholder: "ctrl-c", hint: "For example escape, ctrl-c, alt-left, pageup or f5.",
                error: !value.isEmpty && !chordOk ? "Unknown key" : nil, mono: true
            )
        case .text:
            Field($value, "Text", hint: "A new line presses Enter, \\e is Escape.", lines: 2, mono: true)
        case .modifier:
            RowGroup {
                ChoiceRow("Modifier", modifiers, chosen: holds) { holds = $0 }
            }
        case .arrows:
            BodyText("Tap a side for one step, pull to repeat.", goatty.muted.c)
        case .app, .snippet, .command:
            RowGroup {
                ChoiceRow(listName, offered.map { Option($0.action, $0.label) }, chosen: action) { action = $0 }
            }
        }
    }

    private var modifiers: [Option<Modifier>] {
        let all: [Modifier] = [.ctrl, .alt, .shift, .logo]
        return all.map { Option($0, $0.keyName) }
    }

    private var listName: String {
        switch kind {
        case .snippet: "Snippet"
        case .command: "Command"
        default: "Action"
        }
    }

    @ViewBuilder private var whenHeld: some View {
        SectionTitle("When held")
        ForEach(variants.indices, id: \.self) { i in variant(i) }
        QuietButton("Add", .plus) { variants.append(KeyVariant(label: "", action: .key(key: ""))) }
    }

    private func variantLabel(_ i: Int) -> Binding<String> {
        Binding(get: { variants.indices.contains(i) ? variants[i].label : "" }, set: { new in
            if variants.indices.contains(i) { variants[i].label = new }
        })
    }

    private func variantKey(_ i: Int) -> Binding<String> {
        Binding(get: { variants.indices.contains(i) ? variants[i].action.value : "" }, set: { new in
            if variants.indices.contains(i) { variants[i].action = .key(key: new) }
        })
    }

    @ViewBuilder private func variant(_ i: Int) -> some View {
        if variants.indices.contains(i) {
            HStack(spacing: 8) {
                Field(variantLabel(i), "Label", kind: .code).frame(maxWidth: .infinity)
                if case .key(let key) = variants[i].action {
                    Field(variantKey(i), "Key", error: !key.isEmpty && !isChord(key) ? "Unknown" : nil, mono: true).frame(maxWidth: .infinity)
                } else {
                    Text(verbatim: variants[i].action.words()).style(.bodyMedium, goatty.muted.c).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                }
                IconAction(.x, "Remove") {
                    if variants.indices.contains(i) { variants.remove(at: i) }
                }
            }
        }
    }
}
