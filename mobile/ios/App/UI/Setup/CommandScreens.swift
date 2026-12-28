import SwiftUI

private extension AppState {
    /// Something of the app's own settings that the core keeps.
    func keep(done: @escaping @MainActor () -> Void = {}, work: @escaping @Sendable () throws -> Void) {
        run({ [core = core] in
            try work()
            core.reread(.settings)
        }, done: { _ in done() })
    }
}

private let OPENS_IN: [Option<OpensIn>] = [
    Option(.current, "In the terminal in front"), Option(.tab, "In a new tab"), Option(.splitRight, "Split to the right"), Option(.splitDown, "Split downwards"),
    Option(.splitLeft, "Split to the left"), Option(.splitUp, "Split upwards"), Option(.floating, "In a floating pane"),
]

struct CommandsScreen: View {
    let state: AppState
    @State private var all: [CommandRow] = []
    @State private var round = 0

    init(state: AppState) { self.state = state }

    /// Changes to the settings the core keeps make it look again.
    private struct Reading: Equatable {
        let setup: HostSetup?
        let settings: Settings
        let layout: KeyLayout
        let top: Screen
        let round: Int
    }

    var body: some View {
        let reading = Reading(setup: state.shownSetup, settings: state.core.settings, layout: state.core.keyLayout, top: state.top, round: round)
        Page("Custom commands", onBack: { state.back() }) {
            CommandsPage(all: all, does: does)
        }
        .actions {
            IconAction(.plus, "New command", tint: goatty.text.c) { state.go(.editCommand(nil)) }
        }
        .loadingSetup(state)
        .task(id: reading) {
            all = await offMain { [core = state.core, host = state.shownSetup?.hostId] in core.app.commands(host: host, pane: nil) }
        }
    }

    private var does: CommandActions {
        CommandActions(
            edit: { state.go(.editCommand($0.action)) },
            new: { state.go(.editCommand(nil)) },
            pin: { pin($0) },
            shortcut: { state.go(.shortcut($0.action)) },
            place: { c, to in
                state.keep(done: { round += 1 }, work: { [core = state.core] in try core.app.setCommandPlace(action: c.action, place: to) })
            }
        )
    }

    private func pin(_ c: CommandRow) {
        state.keep(done: { state.say("On the key bar, under More") }, work: { [core = state.core] in
            let layout = core.app.keyLayout()
            let key = BarKey(label: String(c.title.prefix(14)).stripped, action: .app(action: c.action), variants: [])
            let there = (layout.rows + layout.more).contains { row in row.keys.contains { $0.action == key.action } }
            if there { return }
            let more = layout.more.isEmpty ? [KeyRow(keys: [])] : layout.more
            var new = layout
            new.more = [KeyRow(keys: more[0].keys + [key])] + more.dropFirst()
            try core.app.setKeyLayout(layout: new)
        })
    }
}

struct CommandActions {
    var edit: (CommandRow) -> Void = { _ in }
    var new: () -> Void = {}
    var pin: (CommandRow) -> Void = { _ in }
    var shortcut: (CommandRow) -> Void = { _ in }
    var place: (CommandRow, OpensIn) -> Void = { _, _ in }
}

struct CommandsPage: View {
    let all: [CommandRow]
    var does = CommandActions()

    var body: some View {
        let mine = all.filter { $0.source == nil }
        let theirs = all.filter { $0.source != nil }.bucketed(by: { $0.source ?? "" })
        VStack(alignment: .leading, spacing: 12) {
            if mine.isEmpty {
                EmptyNote(.play, "None of your own yet", "A program to start, or keys to send, from the search and the key bar.") {
                    PrimaryButton("New command", .plus, action: does.new)
                }
            } else {
                section("Yours", mine)
            }
            ForEach(theirs) { b in section(b.id, b.items) }
        }
    }

    @ViewBuilder private func section(_ title: String, _ rows: [CommandRow]) -> some View {
        SectionTitle(title)
        RowGroup {
            ForEach(rows, id: \.action) { c in CommandItem(c: c, does: does) }
        }
    }
}

private struct CommandItem: View {
    let c: CommandRow
    let does: CommandActions
    @State private var menu = false
    @State private var placing = false

    var body: some View {
        Item(c.title, onClick: { if c.source == nil { does.edit(c) } else { menu = true } })
            .below {
                VStack(alignment: .leading, spacing: 3) {
                    Text(verbatim: c.detail).style(.bodyMedium, goatty.muted.c, mono: true).lineLimit(1)
                    if !c.keys.isEmpty { ShortcutKeys(keys: c.keys) }
                }
            }
            .controls {
                IconAction(.ellipsis, "More for \(c.title)") { menu = true }
                    .dropdown($menu) {
                        if c.source == nil {
                            MenuItem("Change it", .pencil) { does.edit(c) }
                        }
                        MenuItem("Put on the key bar", .command) { does.pin(c) }
                        MenuItem("Shortcut", .keyboard) { does.shortcut(c) }
                        if c.source != nil {
                            MenuItem("Where it opens", .columns2) { placing = true }
                        }
                    }
            }
            .choice($placing, "Where it opens", OPENS_IN, chosen: c.opensIn) { does.place(c, $0) }
    }
}

struct EditCommandScreen: View {
    let state: AppState
    let action: String?
    @State private var start: CommandDraft?
    @State private var draft: CommandDraft?

    init(state: AppState, action: String?) {
        self.state = state
        self.action = action
    }

    var body: some View {
        if let start, let draft {
            page(start, draft)
        } else {
            goatty.bg.c.ignoresSafeArea().onAppear { load() }
        }
    }

    private func load() {
        let app = state.core.app
        let empty = CommandDraft(id: "", title: "", run: "", opensIn: .current, sends: [], programs: [], words: [])
        var first = empty
        if let action, let saved = try? app.commandDraft(action: action) { first = saved }
        start = first
        draft = first
    }

    private func page(_ start: CommandDraft, _ now: CommandDraft) -> some View {
        let problem = state.core.app.commandProblem(draft: now)
        return EditCommandPage(
            d: now, problem: problem, changed: now != start, onBack: { state.back() }, onChange: { draft = $0 }, onDelete: delete, onSave: { save(now) }
        )
    }

    private var delete: (() -> Void)? {
        guard let action else { return nil }
        return {
            state.keep(done: { state.back() }, work: { [core = state.core] in try core.app.deleteCommand(action: action) })
        }
    }

    private func save(_ d: CommandDraft) {
        state.keep(done: { state.back() }, work: { [core = state.core] in _ = try core.app.saveCommand(draft: d) })
    }
}

struct EditCommandPage: View {
    private let d: CommandDraft
    private let problem: String?
    private let changed: Bool
    private let onBack: () -> Void
    private let onChange: (CommandDraft) -> Void
    private let onDelete: (() -> Void)?
    private let onSave: () -> Void
    @State private var keys: Bool

    init(
        d: CommandDraft, problem: String?, changed: Bool, onBack: @escaping () -> Void = {}, onChange: @escaping (CommandDraft) -> Void = { _ in },
        onDelete: (() -> Void)? = nil, onSave: @escaping () -> Void = {}
    ) {
        self.d = d
        self.problem = problem
        self.changed = changed
        self.onBack = onBack
        self.onChange = onChange
        self.onDelete = onDelete
        self.onSave = onSave
        _keys = State(initialValue: !d.sends.isEmpty)
    }

    private var missing: String? {
        if d.title.stripped.isEmpty { return "Give it a title first" }
        if keys && d.sends.isEmpty { return "Add a key first" }
        if !keys && d.run.stripped.isEmpty { return "Type a command first" }
        return nil
    }

    var body: some View {
        EditorPage(title: d.id.isEmpty ? "New command" : "Change command", changed: changed, wrong: missing ?? problem, onBack: onBack, onSave: onSave, onDelete: onDelete, name: d.title) {
            form
        }
    }

    private func edit<T>(_ path: WritableKeyPath<CommandDraft, T>) -> Binding<T> {
        Binding(get: { d[keyPath: path] }, set: { value in
            var new = d
            new[keyPath: path] = value
            onChange(new)
        })
    }

    private func pick(_ sends: Bool) {
        keys = sends
        var new = d
        if sends { new.run = "" } else { new.sends = [] }
        onChange(new)
    }

    /// What the keys and texts come to.
    private var summary: String {
        let press = d.sends.filter { sendsKey(step: $0) }
        let type = d.sends.filter { !sendsKey(step: $0) }
        var said: [String] = []
        if !press.isEmpty { said.append("Presses " + press.map { spoken($0) }.joined(separator: ", ")) }
        if !type.isEmpty {
            let texts = type.map { t in t.hasPrefix("text:") ? String(t.dropFirst(5)) : t }
            said.append("types " + texts.joined(separator: " "))
        }
        let all = said.joined(separator: ", ")
        return all.prefix(1).uppercased() + all.dropFirst()
    }

    @ViewBuilder private var form: some View {
        Segments([(false, "Runs something"), (true, "Presses keys")], chosen: keys, icons: [.play, .keyboard]) { pick($0) }
        Field(edit(\.title), "Title", placeholder: keys ? "Save and quit" : "Git overview")
        if keys {
            RowGroup {
                TextsRow(title: "Keys and texts", detail: "One after the other. What isn't a key like escape or ctrl-c is typed.", add: "Add one", placeholder: "escape", now: d.sends, onChange: { edit(\.sends).wrappedValue = $0 })
                TextsRow(title: "Only in these programs", detail: "Empty: in all of them", add: "Add a program", placeholder: "vim", now: d.programs, onChange: { edit(\.programs).wrappedValue = $0 })
            }
            if !d.sends.isEmpty { BodyText(summary, goatty.muted.c) }
        } else {
            Field(edit(\.run), "Command", placeholder: "lazygit", mono: true)
            RowGroup {
                ChoiceRow("Where it opens", OPENS_IN, chosen: d.opensIn) { edit(\.opensIn).wrappedValue = $0 }
            }
        }
        if let problem, missing == nil { NoticeCard(goatty.warningTone, problem, icon: .triangleAlert) }
        RowGroup {
            TextsRow(title: "Search words", detail: "What else you may call it", add: "Add a word", placeholder: "git", now: d.words, onChange: { edit(\.words).wrappedValue = $0 })
        }
    }
}

// ---- shortcuts ----

/// The keys held, and the one pressed last.
private func keyParts(_ key: String) -> [String] {
    if key.hasSuffix("-") { return key.dropLast().split(separator: "-").map { String($0) } + ["-"] }
    return key.split(separator: "-", omittingEmptySubsequences: false).map { String($0) }
}

/// `ctrl-shift-t` as it's written on keys.
func spoken(_ key: String) -> String {
    let parts = keyParts(key).map { part -> String in
        if part.count == 1 { return part.uppercased() }
        return part.prefix(1).uppercased() + part.dropFirst()
    }
    return parts.joined(separator: "+")
}

/// Next to each other, and on as many lines as that takes.
private struct ShortcutFlow: Layout {
    var spacing: CGFloat = 6
    var between: CGFloat = 4

    private func arrange(_ subviews: Subviews, _ width: CGFloat) -> (spots: [CGPoint], size: CGSize) {
        var spots: [CGPoint] = []
        var x: CGFloat = 0
        var y: CGFloat = 0
        var tall: CGFloat = 0
        var wide: CGFloat = 0
        for view in subviews {
            let size = view.sizeThatFits(.unspecified)
            if x > 0 && x + size.width > width {
                x = 0
                y += tall + between
                tall = 0
            }
            spots.append(CGPoint(x: x, y: y))
            x += size.width + spacing
            wide = max(wide, x - spacing)
            tall = max(tall, size.height)
        }
        return (spots, CGSize(width: wide, height: y + tall))
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        arrange(subviews, proposal.width ?? .infinity).size
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let spots = arrange(subviews, bounds.width).spots
        for (view, at) in zip(subviews, spots) {
            view.place(at: CGPoint(x: bounds.minX + at.x, y: bounds.minY + at.y), proposal: .unspecified)
        }
    }
}

private struct ShortcutKeys: View {
    let keys: [String]

    var body: some View {
        ShortcutFlow {
            ForEach(keys, id: \.self) { k in Pill(spoken(k)) }
        }
        .padding(.top, 3)
    }
}

/// Reads the shortcuts, and again after a change, after coming back and after `round` moved on.
private struct ReadingShortcuts: ViewModifier {
    let state: AppState
    let round: Int
    @Binding var all: [ShortcutGroup]

    private struct Reading: Equatable {
        let plugins: [PluginCard]?
        let top: Screen
        let round: Int
    }

    func body(content: Content) -> some View {
        content.loadingSetup(state)
            .task(id: Reading(plugins: state.shownSetup?.plugins, top: state.top, round: round)) {
                all = await offMain { [core = state.core, host = state.shownSetup?.hostId] in core.app.shortcuts(host: host) }
            }
    }
}

struct ShortcutsScreen: View {
    let state: AppState
    @State private var all: [ShortcutGroup] = []
    @State private var round = 0
    @State private var menu = false
    @State private var asking = false

    init(state: AppState) { self.state = state }

    var body: some View {
        Page("Shortcuts", onBack: { state.back() }, scroll: false) {
            ShortcutsPage(all: all) { state.go(.shortcut($0.action)) }
        }
        .actions {
            IconAction(.ellipsis, "More", tint: goatty.text.c) { menu = true }
                .dropdown($menu) {
                    MenuItem("Reset all shortcuts", .rotateCcw, enabled: all.contains(where: { g in g.rows.contains(where: { $0.changed }) })) { asking = true }
                }
        }
        .modifier(ReadingShortcuts(state: state, round: round, all: $all))
        .ask($asking) {
            Ask("Reset all shortcuts?", confirm: "Reset", danger: true, onConfirm: {
                asking = false
                state.keep(done: { round += 1 }, work: { [core = state.core] in try core.app.resetShortcuts(action: nil) })
            }, onDismiss: { asking = false }) {
                BodyText("They become what goatty starts with.")
            }
        }
    }
}

struct ShortcutsPage: View {
    let all: [ShortcutGroup]
    var onOpen: (ShortcutRow) -> Void = { _ in }
    @State private var query = ""

    private var shown: [ShortcutGroup] {
        let words = query.lowercased().split(separator: " ")
        let left = all.map { g in ShortcutGroup(title: g.title, rows: g.rows.filter { fits($0, words) }) }
        return left.filter { !$0.rows.isEmpty }
    }

    private func fits(_ r: ShortcutRow, _ words: [Substring]) -> Bool {
        let keys = r.keys.map { "\($0) \(spoken($0))" }.joined(separator: " ")
        let text = "\(r.label) \(r.action) \(keys)".lowercased()
        return words.allSatisfy { text.contains($0) }
    }

    var body: some View {
        let groups = shown
        VStack(alignment: .leading, spacing: 12) {
            FilterField($query, "Search shortcuts")
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 2) {
                    if groups.isEmpty && !all.isEmpty { EmptyNote(.search, "Nothing found") }
                    ForEach(groups, id: \.title) { g in
                        SectionTitle(g.title).padding(.bottom, 8)
                        group(g.rows, key: { $0.action }) { r in row(r) }
                    }
                }
                .padding(.bottom, 24)
            }
        }
    }

    private func row(_ r: ShortcutRow) -> some View {
        Item(r.label, onClick: { onOpen(r) })
            .below {
                if r.keys.isEmpty {
                    Text("None").style(.bodyMedium, goatty.faint.c)
                } else {
                    ShortcutKeys(keys: r.keys)
                }
            }
            .trailing { Leads() }
    }
}

struct ShortcutScreen: View {
    let state: AppState
    let action: String
    @State private var all: [ShortcutGroup] = []
    @State private var round = 0
    @State private var adding = false

    init(state: AppState, action: String) {
        self.state = state
        self.action = action
    }

    var body: some View {
        let r = all.flatMap { $0.rows }.first { $0.action == action }
        Page(r?.label ?? "Shortcut", onBack: { state.back() }) {
            if let r {
                ShortcutPage(r: r, warning: { check($0).warning }, onRemove: { bind($0, on: false) }, onAdd: { adding = true })
            }
        }
        .actions {
            if r?.changed == true {
                IconAction(.rotateCcw, "Reset", tint: goatty.text.c) {
                    state.keep(done: { round += 1 }, work: { [core = state.core, action] in try core.app.resetShortcuts(action: action) })
                }
            }
        }
        .modifier(ReadingShortcuts(state: state, round: round, all: $all))
        .ask($adding) {
            Recorder(
                check: { check($0) }, isChord: { state.core.app.isChord(chord: $0) }, spell: { state.core.app.spellKey(key: $0) }, onDismiss: { adding = false },
                onKey: { key in
                    adding = false
                    bind(key, on: true)
                }
            )
        }
    }

    private func check(_ key: String) -> ShortcutCheck { state.core.app.checkShortcut(action: action, key: key) }

    private func bind(_ key: String, on: Bool) {
        state.keep(done: { round += 1 }, work: { [core = state.core, action] in try core.app.setShortcut(action: action, key: key, on: on) })
    }
}

struct ShortcutPage: View {
    let r: ShortcutRow
    var warning: (String) -> String? = { _ in nil }
    var onRemove: (String) -> Void = { _ in }
    var onAdd: () -> Void = {}

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            RowGroup {
                ForEach(r.keys, id: \.self) { k in
                    Item(spoken(k), warning(k), icon: .keyboard)
                        .controls {
                            IconAction(.x, "Remove \(spoken(k))") { onRemove(k) }
                        }
                }
                Item(r.keys.isEmpty ? "Add a shortcut" : "Add another", icon: .plus, onClick: onAdd)
            }
            BodyText("For a keyboard connected to this phone.", goatty.muted.c)
        }
    }
}

/// Press it on a real keyboard, or put it together by touch.
struct Recorder: View {
    let check: (String) -> ShortcutCheck
    let isChord: (String) -> Bool
    let spell: (KeyInput) -> String?
    let onDismiss: () -> Void
    var start = ""
    let onKey: (String) -> Void
    @State private var key: String?

    var body: some View {
        Ask("New shortcut", confirm: "Use it", enabled: key != nil, onConfirm: { if let key { onKey(key) } }, onDismiss: onDismiss) {
            RecorderParts(check: check, isChord: isChord, spell: spell, start: start) { key = $0 }
        }
    }
}

/// `onKey` gets nothing while what's there can't be used.
struct RecorderParts: View {
    private let check: (String) -> ShortcutCheck
    private let isChord: (String) -> Bool
    private let spell: (KeyInput) -> String?
    private let onKey: (String?) -> Void
    @State private var held: Set<String>
    @State private var last: String
    /// Counts the taps on what's held.
    @State private var turn = 0

    init(check: @escaping (String) -> ShortcutCheck, isChord: @escaping (String) -> Bool, spell: @escaping (KeyInput) -> String?, start: String = "", onKey: @escaping (String?) -> Void) {
        self.check = check
        self.isChord = isChord
        self.spell = spell
        self.onKey = onKey
        let parts = keyParts(start)
        _held = State(initialValue: start.isEmpty ? ["ctrl"] : Set(parts.dropLast()))
        _last = State(initialValue: start.isEmpty ? "" : parts.last ?? "")
    }

    private var key: String {
        let mods = ["ctrl", "alt", "shift"].filter { held.contains($0) }
        return (mods + [last.stripped.lowercased()]).joined(separator: "-")
    }

    var body: some View {
        let key = self.key
        let known = !last.stripped.isEmpty && isChord(key)
        let c: ShortcutCheck? = known ? check(key) : nil
        let result: String? = known && c?.problem == nil ? key : nil
        VStack(alignment: .leading, spacing: 12) {
            BodyText("Press it on your keyboard, or put it together here.", goatty.muted.c)
            HStack(spacing: 8) {
                ForEach(["ctrl", "alt", "shift"], id: \.self) { m in chip(m) }
            }
            // Above the field, or the keyboard would cover it.
            if let problem = c?.problem {
                NoticeCard(goatty.warningTone, problem, icon: .triangleAlert)
            } else {
                if let taken = c?.takenBy { NoticeCard(goatty.warningTone, "Taken from: \(taken)", icon: .info) }
                if let warning = c?.warning { NoticeCard(goatty.warningTone, warning, icon: .info) }
            }
            Field($last, "Key", placeholder: "t", hint: "A letter, or a name like f5, left or enter.", error: !last.stripped.isEmpty && !known ? "Unknown key" : nil, kind: .code)
        }
        .background { KeyCatcher(turn: turn) { pressed($0) } }
        .onChange(of: result, initial: true) { onKey(result) }
    }

    private func chip(_ m: String) -> some View {
        let on = held.contains(m)
        return Button {
            if on { held.remove(m) } else { held.insert(m) }
            turn += 1
        } label: {
            HStack(spacing: 6) {
                if on { Glyph(.check, size: 16, tint: goatty.accentText.c) }
                Text(m.capitalized).style(.labelLarge, on ? goatty.accentText.c : goatty.text.c)
            }
            .padding(.horizontal, 14).frame(minHeight: 44).plate(on ? goatty.accentSoft.c : goatty.control.c, Round.small).contentShape(.rect)
        }
        .buttonStyle(Pressed(radius: Round.small)).accessibilityAddTraits(on ? .isSelected : [])
    }

    /// Whether the key was taken.
    private func pressed(_ press: UIKey) -> Bool {
        if HardwareKeys.isModifier(press) { return false }
        if let input = HardwareKeys.input(press, .press), let spelled = spell(input) {
            let parts = keyParts(spelled)
            held = Set(parts.dropLast())
            last = parts.last ?? ""
        }
        return true
    }
}

/// Gets the keys of a real keyboard while no field is being typed in. The
/// phone's own keyboard sends text, not keys.
private struct KeyCatcher: UIViewRepresentable {
    let turn: Int
    let pressed: (UIKey) -> Bool

    func makeUIView(context: Context) -> Catcher { Catcher() }

    func updateUIView(_ view: Catcher, context: Context) {
        view.pressed = pressed
        if view.turn != turn {
            view.turn = turn
            view.take()
        }
    }

    final class Catcher: UIView {
        var pressed: (UIKey) -> Bool = { _ in false }
        var turn = 0

        override var canBecomeFirstResponder: Bool { true }

        override func didMoveToWindow() {
            super.didMoveToWindow()
            // The dialog has to be there first.
            if window != nil { DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) { [weak self] in self?.take() } }
        }

        func take() {
            if window != nil, fieldInUse() == nil { becomeFirstResponder() }
        }

        override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
            var rest = Set<UIPress>()
            for press in presses {
                if let key = press.key, pressed(key) { continue }
                rest.insert(press)
            }
            if !rest.isEmpty { super.pressesBegan(rest, with: event) }
        }
    }
}
