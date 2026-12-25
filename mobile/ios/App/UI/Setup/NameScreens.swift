import SwiftUI

// Aliases and expansions: short words that stand for commands. They look and
// work the same, the user's own first and those of each plugin after them.

private extension String {
    var saysNothing: Bool { stripped.isEmpty }
}

/// One such word.
struct ShortRow {
    let key: String
    let short: String
    let long: String
    let about: String
    let on: Bool
    /// Nil: the user's own.
    let source: String?
    var note: String? = nil
    let onOpen: () -> Void
    let onSwitch: (Bool) -> Void
}

struct ShortGroup {
    let title: String
    var rows: [ShortRow]
}

/// The user's, then each plugin's.
private func grouped(_ rows: [ShortRow], own: String = "Yours") -> [ShortGroup] {
    var all: [ShortGroup] = []
    let mine = rows.filter { $0.source == nil }
    if !mine.isEmpty { all.append(ShortGroup(title: own, rows: mine)) }
    var theirs: [ShortGroup] = []
    for row in rows {
        guard let source = row.source else { continue }
        if let at = theirs.firstIndex(where: { $0.title == source }) {
            theirs[at].rows.append(row)
        } else {
            theirs.append(ShortGroup(title: source, rows: [row]))
        }
    }
    return all + theirs
}

/// One thing in the list, which only draws what's on screen.
private struct ShortEntry: Identifiable {
    let id: String
    var title: String? = nil
    var row: ShortRow? = nil
    var first = false
    var last = false
}

/// The list with its search. `before` and `after` scroll with it.
struct ShortList<Before: View, After: View, Nothing: View>: View {
    let groups: [ShortGroup]
    let hint: String
    let before: Before
    let after: After
    let empty: Nothing
    @State private var query: String

    init(groups: [ShortGroup], hint: String, start: String = "", @ViewBuilder before: () -> Before, @ViewBuilder after: () -> After, @ViewBuilder empty: () -> Nothing) {
        self.groups = groups
        self.hint = hint
        self.before = before()
        self.after = after()
        self.empty = empty()
        _query = State(initialValue: start)
    }

    private var many: Bool { groups.reduce(0) { $0 + $1.rows.count } > 8 }

    private var words: String { query.stripped.lowercased() }

    private func fits(_ r: ShortRow) -> Bool {
        let text = "\(r.short) \(r.long) \(r.about) \(r.source ?? "")".lowercased()
        return words.split(separator: " ").allSatisfy { text.contains($0) }
    }

    private var shown: [ShortGroup] {
        if words.isEmpty || !many { return groups }
        return groups.map { g in ShortGroup(title: g.title, rows: g.rows.filter { fits($0) }) }.filter { !$0.rows.isEmpty }
    }

    private var entries: [ShortEntry] {
        var all: [ShortEntry] = []
        for g in shown {
            all.append(ShortEntry(id: g.title, title: g.title))
            for (i, r) in g.rows.enumerated() {
                all.append(ShortEntry(id: "\(g.title) \(r.key)", row: r, first: i == 0, last: i == g.rows.count - 1))
            }
        }
        return all
    }

    var body: some View {
        VStack(spacing: 12) {
            if many { FilterField($query, hint) }
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    if words.isEmpty { before }
                    if groups.isEmpty { empty }
                    if shown.isEmpty && !groups.isEmpty { EmptyNote(.search, "Nothing found") }
                    ForEach(entries) { e in entry(e) }
                    if words.isEmpty { after }
                }
                .padding(.bottom, 80)
            }
            .scrollDismissesKeyboard(.interactively)
        }
        .frame(maxHeight: .infinity, alignment: .top)
    }

    @ViewBuilder private func entry(_ e: ShortEntry) -> some View {
        if let title = e.title {
            SectionTitle(title).padding(.bottom, 10)
        } else if let row = e.row {
            RowGroupPart(first: e.first, last: e.last) { ShortItem(r: row) }.padding(.top, e.first ? 0 : 2)
        }
    }
}

extension ShortList where Before == EmptyView {
    init(groups: [ShortGroup], hint: String, start: String = "", @ViewBuilder after: () -> After, @ViewBuilder empty: () -> Nothing) {
        self.init(groups: groups, hint: hint, start: start, before: { EmptyView() }, after: after, empty: empty)
    }
}

extension ShortList where After == EmptyView {
    init(groups: [ShortGroup], hint: String, start: String = "", @ViewBuilder before: () -> Before, @ViewBuilder empty: () -> Nothing) {
        self.init(groups: groups, hint: hint, start: start, before: before, after: { EmptyView() }, empty: empty)
    }
}

private struct ShortItem: View {
    let r: ShortRow

    var body: some View {
        Item(r.short, titleColor: r.on ? goatty.text.c : goatty.muted.c, onClick: r.onOpen)
            .below {
                VStack(alignment: .leading, spacing: 3) {
                    Text(r.long).style(.bodyMedium, goatty.muted.c, mono: true).lineLimit(1)
                    if let line = r.note ?? (r.about.saysNothing ? nil : r.about) {
                        Text(line).style(.bodySmall, r.note != nil ? goatty.warningTone.front : goatty.faint.c).lineLimit(1)
                    }
                }
            }
            .controls { Flip(on: r.on, onChange: r.onSwitch).accessibilityLabel(r.short) }
    }
}

// ---- aliases ----

struct AliasesScreen: View {
    let state: AppState

    var body: some View {
        HostPage(state: state, title: "Aliases", actions: { _ in
            IconAction(.plus, "New alias", tint: goatty.text.c) { state.go(.editAlias(suffix: false, name: nil)) }
        }, scroll: false, about: ["aliases.", "suffix_aliases."]) { s in
            list(s)
        }
    }

    private func rows(_ all: [AliasRow], _ suffix: Bool, _ host: String) -> [ShortRow] {
        all.map { a in
            let flip: (Bool) -> Void = { on in
                state.edit({ [core = state.core] in try core.app.setAliasOn(host: host, suffix: suffix, plugin: a.plugin, name: a.name, on: on) })
            }
            let tap: () -> Void = {
                if a.source == nil { state.go(.editAlias(suffix: suffix, name: a.name)) } else { flip(!a.enabled) }
            }
            return ShortRow(
                key: "\(suffix) \(a.plugin) \(a.name)", short: suffix ? ".\(a.name)" : a.name, long: a.command, about: a.description, on: a.enabled, source: a.source,
                note: a.replaced && a.enabled ? "Another one with this name is used" : nil, onOpen: tap, onSwitch: flip
            )
        }
    }

    private func groups(_ s: HostSetup) -> [ShortGroup] {
        var all = grouped(rows(s.aliases, false, s.hostId))
        let endings = rows(s.suffixAliases, true, s.hostId)
        if !endings.isEmpty { all.append(ShortGroup(title: "Open files by their ending", rows: endings)) }
        return all
    }

    private func list(_ s: HostSetup) -> some View {
        ShortList(groups: groups(s), hint: "Search aliases", after: { more }) {
            EmptyNote(.tag, "No aliases yet", "A short name for a command you type often.") {
                PrimaryButton("New alias", .plus) { state.go(.editAlias(suffix: false, name: nil)) }
            }
        }
    }

    private var more: some View {
        RowGroup {
            Item("Open files by their ending", "Type a file's name to open it", icon: .fileText, onClick: { state.go(.editAlias(suffix: true, name: nil)) })
                .trailing { Glyph(.plus, size: 18) }
            Item("Copy your aliases", "From your startup files", icon: .copy, onClick: { state.go(.foundAliases) })
                .trailing { Leads() }
        }
        .padding(.top, 14)
    }
}

struct EditAliasScreen: View {
    let state: AppState
    let suffix: Bool
    let name: String?

    var body: some View {
        if let setup = rememberSetup(state).1 {
            AliasEditor(state: state, setup: setup, suffix: suffix, name: name).id(setup.hostId)
        }
    }
}

private struct AliasEditor: View {
    let state: AppState
    let host: String
    let suffix: Bool
    let name: String?
    @State private var start: AliasDraft
    @State private var draft: AliasDraft

    init(state: AppState, setup: HostSetup, suffix: Bool, name: String?) {
        self.state = state
        host = setup.hostId
        self.suffix = suffix
        self.name = name
        let old = (suffix ? setup.suffixAliases : setup.aliases).first { $0.name == name && $0.source == nil }
        let first = old.map { AliasDraft(name: $0.name, command: $0.command, description: $0.description, group: $0.group, enabled: $0.enabled) }
            ?? AliasDraft(name: "", command: "", description: "", group: "", enabled: true)
        _start = State(initialValue: first)
        _draft = State(initialValue: first)
    }

    private var problem: String? {
        if draft.name.saysNothing { return nil }
        return state.core.app.aliasProblem(host: host, suffix: suffix, old: name, name: draft.name)
    }

    var body: some View {
        EditAliasPage(
            d: draft, suffix: suffix, new: name == nil, changed: draft != start, problem: problem,
            onBack: { state.back() }, onChange: { draft = $0 }, onDelete: { delete() }, onSave: { save() }
        )
    }

    private func delete() {
        guard let name else { return }
        state.edit({ [core = state.core, host, suffix] in try core.app.deleteAlias(host: host, suffix: suffix, name: name) }, done: { state.back() })
    }

    private func save() {
        let d = draft
        state.edit({ [core = state.core, host, suffix, name] in try core.app.saveAlias(host: host, suffix: suffix, old: name, draft: d) }, done: { state.back() })
    }
}

struct EditAliasPage: View {
    let d: AliasDraft
    let suffix: Bool
    let new: Bool
    let changed: Bool
    let problem: String?
    var onBack: () -> Void = {}
    var onChange: (AliasDraft) -> Void = { _ in }
    var onDelete: () -> Void = {}
    var onSave: () -> Void = {}

    private var title: String {
        if suffix { return "Files by their ending" }
        return new ? "New alias" : "Change alias"
    }

    private var wrong: String? {
        if d.name.saysNothing { return suffix ? "Type the ending first" : "Type a name first" }
        if d.command.saysNothing { return "Type a command first" }
        return problem
    }

    private func text(_ path: WritableKeyPath<AliasDraft, String>) -> Binding<String> {
        Binding(get: { d[keyPath: path] }, set: { value in
            var next = d
            next[keyPath: path] = value
            onChange(next)
        })
    }

    var body: some View {
        EditorPage(title: title, changed: changed, wrong: wrong, onBack: onBack, onSave: onSave, onDelete: new ? nil : onDelete, name: d.name) {
            if suffix { ending } else { alias }
        }
    }

    @ViewBuilder private var ending: some View {
        Field(text(\.name), "Ending", placeholder: "md", error: problem, mono: true)
        Field(text(\.command), "Opens with", placeholder: "glow", hint: "The file goes after it.", mono: true)
        if !d.name.saysNothing && !d.command.saysNothing {
            let file = "notes." + String(d.name.stripped.drop { $0 == "." })
            Becomes(typed: file, runs: "\(d.command.stripped) \(file)")
        }
    }

    @ViewBuilder private var alias: some View {
        Field(text(\.name), "Name", placeholder: "gs", error: problem, mono: true)
        Field(text(\.command), "Command", placeholder: "git status", mono: true)
        Field(text(\.description), "Description", hint: "Only if you want one.")
    }
}

/// What one types, and what comes of it.
private struct Becomes: View {
    let typed: String
    let runs: String

    var body: some View {
        SectionTitle("What it does")
        CodeBlock("\(typed)\n\(runs)")
    }
}

// ---- expansions ----

struct ExpansionsScreen: View {
    let state: AppState

    var body: some View {
        HostPage(state: state, title: "Expansions", actions: { _ in
            IconAction(.plus, "New expansion", tint: goatty.text.c) { state.go(.editExpansion(plugin: "", id: "")) }
        }, scroll: false, about: ["expansions."]) { s in
            list(s)
        }
    }

    private func rows(_ s: HostSetup) -> [ShortRow] {
        let host = s.hostId
        return s.expansions.map { e in
            let tap: () -> Void = { state.go(.editExpansion(plugin: e.plugin, id: e.id)) }
            let flip: (Bool) -> Void = { on in
                state.edit({ [core = state.core] in try core.app.setExpansionOn(host: host, plugin: e.plugin, id: e.id, on: on) })
            }
            return ShortRow(key: "\(e.plugin) \(e.id)", short: e.say, long: e.to, about: e.description, on: e.enabled, source: e.source, onOpen: tap, onSwitch: flip)
        }
    }

    private func list(_ s: HostSetup) -> some View {
        ShortList(groups: grouped(rows(s)), hint: "Search expansions", before: { switches(s) }) {
            EmptyNote(.replace, "No expansions yet", "Words like undo last commit that turn into the command.") {
                PrimaryButton("New expansion", .plus) { state.go(.editExpansion(plugin: "", id: "")) }
            }
        }
    }

    private func switches(_ s: HostSetup) -> some View {
        let host = s.hostId
        return RowGroup {
            SwitchItem("Expand as you type", "Space turns your words into a command", on: s.config.expansions) { on in
                state.configure(host) { $0.expansions = on }
            }
            if s.config.expansions {
                SwitchItem("Show the command first", "Next to the words you typed", on: s.config.expansionHint) { on in
                    state.configure(host) { $0.expansionHint = on }
                }
            }
        }
    }
}

struct EditExpansionScreen: View {
    let state: AppState
    let plugin: String
    let id: String

    var body: some View {
        if let setup = rememberSetup(state).1 {
            ExpansionEditor(state: state, host: setup.hostId, plugin: plugin, id: id).id(setup.hostId)
        }
    }
}

private struct ExpansionEditor: View {
    let state: AppState
    let host: String
    let plugin: String
    let id: String
    @State private var start: ExpansionDraft
    @State private var draft: ExpansionDraft

    init(state: AppState, host: String, plugin: String, id: String) {
        self.state = state
        self.host = host
        self.plugin = plugin
        self.id = id
        let new = ExpansionDraft(id: "", say: "", to: "", description: "", atStart: nil, enabled: true)
        let first = id.isEmpty ? new : ((try? state.core.app.expansionDraft(host: host, plugin: plugin, id: id)) ?? new)
        _start = State(initialValue: first)
        _draft = State(initialValue: first)
    }

    var body: some View {
        let remove: (() -> Void)? = draft.id.isEmpty ? nil : { delete() }
        EditExpansionPage(
            d: draft, check: state.core.app.checkExpansion(draft: draft), changed: draft != start,
            onBack: { state.back() }, onChange: { draft = $0 }, onDelete: remove, onSave: { save() }
        )
    }

    private func delete() {
        state.edit({ [core = state.core, host, id] in try core.app.deleteExpansion(host: host, id: id) }, done: { state.back() })
    }

    private func save() {
        let d = draft
        state.edit({ [core = state.core, host, plugin, id] in
            try core.app.saveExpansion(host: host, draft: d)
            // The user's takes the place of the plugin's.
            if !plugin.isEmpty { try core.app.setExpansionOn(host: host, plugin: plugin, id: id, on: false) }
        }, done: { state.back() })
    }
}

struct EditExpansionPage: View {
    let d: ExpansionDraft
    let check: ExpansionCheck
    let changed: Bool
    var onBack: () -> Void = {}
    var onChange: (ExpansionDraft) -> Void = { _ in }
    var onDelete: (() -> Void)? = nil
    var onSave: () -> Void = {}

    private var wrong: String? {
        if d.say.saysNothing { return "Type what you say first" }
        if d.to.saysNothing { return "Type what it becomes first" }
        return check.sayProblem ?? check.toProblem
    }

    private func text(_ path: WritableKeyPath<ExpansionDraft, String>) -> Binding<String> {
        Binding(get: { d[keyPath: path] }, set: { value in
            var next = d
            next[keyPath: path] = value
            onChange(next)
        })
    }

    var body: some View {
        EditorPage(title: d.id.isEmpty ? "New expansion" : "Change expansion", changed: changed, wrong: wrong, onBack: onBack, onSave: onSave, onDelete: onDelete, name: d.say) {
            fields
        }
    }

    @ViewBuilder private var fields: some View {
        Field(text(\.say), "Words", placeholder: "last {n} commits", hint: "A word in braces stands for whatever is typed there.", error: check.sayProblem, kind: .code)
        Field(text(\.to), "Command", placeholder: "git log -n {n}", error: check.toProblem, mono: true)
        if check.example.count == 2 { Becomes(typed: check.example[0], runs: check.example[1]) }
        if let advice = check.advice { NoticeCard(goatty.warningTone, advice, icon: .info) }
        RowGroup { place }
        Field(text(\.description), "Description", hint: "Only if you want one.")
    }

    private var place: some View {
        let choices: [Option<Bool?>] = [Option(nil, "Automatic"), Option(true, "First words"), Option(false, "Anywhere")]
        return InlinePick(title: "Where it counts", choices: choices, now: d.atStart) { value in
            var next = d
            next.atStart = value
            onChange(next)
        }
    }
}
