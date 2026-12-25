import SwiftUI

extension SnippetRow {
    /// Its name for the key bar and shortcuts.
    var action: String { "snippet.\(plugin).\(id)" }
    var key: String { "\(plugin)/\(id)" }
}

/// Those that fit, the best first; without anything to look for, all of them.
func matching(_ all: [SnippetRow], query: String, topic: String?) -> [SnippetRow] {
    let about = topic.map { t in all.filter { $0.tags.contains(t) } } ?? all
    let wanted = query.stripped
    if wanted.isEmpty { return about }
    let labels = about.map { s -> String in
        let command = s.line.map(\.text).joined()
        let words = [s.title, command, s.description] + s.tags + s.words
        return words.filter { !$0.stripped.isEmpty }.joined(separator: "\n")
    }
    return search(query: wanted, labels: labels).map { about[Int($0.index)] }
}

/// The topics there are, those with the most first.
func topics(_ all: [SnippetRow]) -> [String] {
    var counts: [String: Int] = [:]
    for s in all {
        for t in s.tags { counts[t, default: 0] += 1 }
    }
    return counts.sorted { $0.value != $1.value ? $0.value > $1.value : $0.key < $1.key }.map(\.key)
}

/// The user's own first, then each plugin's.
func bySource(_ rows: [SnippetRow]) -> [Bucket<String?, SnippetRow>] {
    let all = rows.bucketed(by: { $0.source })
    return all.filter { $0.id == nil } + all.filter { $0.id != nil }
}

struct Topics: View {
    let all: [String]
    let chosen: String?
    let onPick: (String?) -> Void

    var body: some View {
        if all.count >= 2 {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    chip(nil)
                    ForEach(all, id: \.self) { t in chip(t) }
                }
            }
        }
    }

    private func chip(_ t: String?) -> some View {
        let on = t == chosen
        return Button { onPick(on ? nil : t) } label: {
            Text(t ?? "All").style(.labelLarge, on ? goatty.accentText.c : goatty.muted.c)
                .padding(.horizontal, 14).frame(minHeight: 36).plate(on ? goatty.accentSoft.c : goatty.control.c, Round.small)
                .padding(.vertical, 4).contentShape(.rect)
        }
        .buttonStyle(.plain).accessibilityAddTraits(on ? .isSelected : [])
    }
}

/// One snippet in a list: what it's for, and its command below.
struct SnippetItem<Trailing: View>: View {
    private let s: SnippetRow
    private let onClick: () -> Void
    private let onLongClick: (() -> Void)?
    private let trailing: () -> Trailing

    init(s: SnippetRow, onClick: @escaping () -> Void, onLongClick: (() -> Void)? = nil, @ViewBuilder trailing: @escaping () -> Trailing) {
        self.s = s
        self.onClick = onClick
        self.onLongClick = onLongClick
        self.trailing = trailing
    }

    var body: some View {
        if Trailing.self != EmptyView.self {
            item.controls {
                if s.deletes { Pill("Deletes", goatty.dangerTone) }
                trailing()
            }
        } else if s.deletes {
            item.trailing { Pill("Deletes", goatty.dangerTone) }
        } else {
            item
        }
    }

    private var item: Item {
        let off = !s.enabled || !s.missing.isEmpty
        return Item(s.title, titleColor: off ? goatty.muted.c : goatty.text.c, onLongClick: onLongClick, onClick: onClick)
            .below {
                VStack(alignment: .leading, spacing: 3) {
                    CommandLine(parts: s.line)
                    if !s.missing.isEmpty {
                        Text("Needs " + s.missing.joined(separator: ", ")).style(.bodySmall, goatty.warningTone.front)
                    } else if !s.enabled {
                        Text("Switched off").style(.bodySmall, goatty.faint.c)
                    }
                }
            }
    }
}

extension SnippetItem where Trailing == EmptyView {
    init(s: SnippetRow, onClick: @escaping () -> Void, onLongClick: (() -> Void)? = nil) {
        self.init(s: s, onClick: onClick, onLongClick: onLongClick) { EmptyView() }
    }
}

struct SnippetsScreen: View {
    let state: AppState
    @State private var menu = false
    @State private var importing = false

    init(state: AppState) { self.state = state }

    var body: some View {
        HostPage(state: state, title: "Snippets", actions: { s in actions(s) }, scroll: false, about: ["snippets."], plain: true) { s in
            SnippetLibrary(all: s.snippets, editable: s.state == .ready, onNew: { new() }, onOpen: { state.go(.editSnippet(plugin: $0.plugin, id: $0.id)) })
        }
        .openTextFile($importing) { read in add(read) }
    }

    private func new() { state.go(.editSnippet(plugin: "", id: "")) }

    @ViewBuilder private func actions(_ s: HostSetup) -> some View {
        if s.state == .ready {
            IconAction(.plus, "New snippet", tint: goatty.text.c) { new() }
            IconAction(.ellipsis, "More", tint: goatty.text.c) { menu = true }
                .dropdown($menu) {
                    MenuItem("Share your snippets", .upload, enabled: s.snippets.contains(where: { $0.source == nil })) {
                        state.run({ [core = state.core, host = s.hostId] in try core.app.exportSnippets(host: host) }, done: { share($0) })
                    }
                    MenuItem("Add from a file", .download) { importing = true }
                }
        }
    }

    private func add(_ read: Result<(name: String, text: String), Error>) {
        switch read {
        case .failure(let e):
            if !e.isCancel { state.say(e.words) }
        case .success(let file):
            guard let host = state.setupHost else { return }
            let added = Mutex<UInt32>(0)
            state.edit({ [core = state.core] in
                let n = try core.app.importSnippets(host: host, text: file.text)
                added.with { $0 = n }
            }, done: {
                let n = added.with { $0 }
                state.say(n == 0 ? "Nothing new in it" : n == 1 ? "Added 1 snippet" : "Added \(n) snippets")
            })
        }
    }
}

struct SnippetLibrary: View {
    let all: [SnippetRow]
    let editable: Bool
    var onNew: () -> Void = {}
    var onOpen: (SnippetRow) -> Void = { _ in }
    @State private var query = ""
    @State private var topic: String?

    var body: some View {
        let shown = matching(all, query: query, topic: topic)
        VStack(alignment: .leading, spacing: 12) {
            FilterField($query, "Search snippets")
            Topics(all: topics(all), chosen: topic) { topic = $0 }
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 2) {
                    if editable, query.stripped.isEmpty, topic == nil, !all.contains(where: { $0.source == nil }) {
                        EmptyNote(.braces, "None of your own yet", "Keep a command, with blanks for what changes.") {
                            PrimaryButton("New snippet", .plus, action: onNew)
                        }
                    }
                    if shown.isEmpty { EmptyNote(.search, "Nothing found") }
                    if !query.stripped.isEmpty {
                        group(shown, key: { $0.key }) { s in row(s) }
                    } else {
                        ForEach(bySource(shown)) { b in
                            SectionTitle(b.id ?? "Yours").padding(.bottom, 8)
                            group(b.items, key: { $0.key }) { s in row(s) }
                        }
                    }
                }
                .padding(.bottom, 80)
            }
        }
    }

    private func row(_ s: SnippetRow) -> some View {
        SnippetItem(s: s, onClick: { if editable { onOpen(s) } })
    }
}

// ---- writing one ----

struct EditSnippetScreen: View {
    let state: AppState
    let plugin: String
    let id: String
    let line: String

    init(state: AppState, plugin: String, id: String, line: String = "") {
        self.state = state
        self.plugin = plugin
        self.id = id
        self.line = line
    }

    var body: some View {
        ZStack {
            if let setup = state.shownSetup {
                SnippetEditor(state: state, setup: setup, plugin: plugin, id: id, line: line).id(setup.hostId)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(goatty.bg.c.ignoresSafeArea())
        .loadingSetup(state)
    }
}

/// The draft of one snippet of one host.
private struct SnippetEditor: View {
    let state: AppState
    let setup: HostSetup
    let plugin: String
    let id: String
    let line: String
    @State private var start: SnippetDraft?
    @State private var draft: SnippetDraft?

    var body: some View {
        if let start, let draft {
            page(start, draft)
        } else {
            Color.clear.onAppear { load() }
        }
    }

    private func load() {
        let app = state.core.app
        let first: SnippetDraft
        if id.isEmpty {
            first = app.newSnippet(line: line)
        } else {
            first = (try? app.snippetDraft(host: setup.hostId, plugin: plugin, id: id)) ?? app.newSnippet(line: "")
        }
        start = first
        draft = first
    }

    private func page(_ start: SnippetDraft, _ now: SnippetDraft) -> some View {
        let host = setup.hostId
        let check = state.core.app.checkSnippet(host: host, draft: now)
        return EditSnippetPage(
            d: now, check: check, changed: now != start || !line.isEmpty, topics: topics(setup.snippets),
            onBack: { state.back() }, onChange: { draft = $0 }, onDelete: delete(host, now), onSave: { save(host, now) }
        )
    }

    private func delete(_ host: String, _ d: SnippetDraft) -> (() -> Void)? {
        guard !d.id.isEmpty else { return nil }
        return {
            state.edit({ [core = state.core, id] in try core.app.deleteSnippet(host: host, id: id) }, done: { state.back() })
        }
    }

    private func save(_ host: String, _ d: SnippetDraft) {
        state.edit({ [core = state.core] in _ = try core.app.saveSnippet(host: host, draft: d) }, done: { state.back() })
    }
}

private let BLANK_KINDS: [Option<BlankKind>] = [
    Option(.text, "Text"), Option(.choice, "One of a list"), Option(.integer, "Whole number"), Option(.number, "Number"),
    Option(.path, "File"), Option(.folder, "Folder"), Option(.flag, "Yes or no"),
]

/// The cursor in a field, kept while a dialog has the keyboard.
@MainActor private struct CaretPlace {
    weak var field: (UIView & UITextInput)?
    let range: UITextRange?

    /// False: the field is gone.
    func type(_ text: String) -> Bool {
        guard let field, field.window != nil, field.becomeFirstResponder() else { return false }
        if let range { field.selectedTextRange = range }
        field.insertText(text)
        return true
    }
}

/// A word for a blank as the line can have it between braces.
private func blankId(_ name: String) -> String {
    let kept: [Character] = name.lowercased().map { c in c.isASCII && (c.isLetter || c.isNumber) ? c : "_" }
    let id = String(kept).split(separator: "_").joined(separator: "_")
    guard let first = id.first else { return "" }
    return first.isNumber ? "_" + id : id
}

struct EditSnippetPage: View {
    let d: SnippetDraft
    let check: SnippetCheck
    let changed: Bool
    /// Those there are, to pick from.
    var topics: [String] = []
    var onBack: () -> Void = {}
    var onChange: (SnippetDraft) -> Void = { _ in }
    var onDelete: (() -> Void)?
    var onSave: () -> Void = {}
    /// The name of a new blank is asked for.
    @State private var adding = false
    /// Where it goes. Nil: at the end of the line.
    @State private var into: CaretPlace?

    var body: some View {
        EditorPage(
            title: title, changed: changed, wrong: wrong, onBack: onBack, onSave: onSave, onDelete: onDelete, name: d.title.stripped.isEmpty ? "this snippet" : d.title,
            keys: { _ in
                SignKey(label: "Blank", icon: .braces, spoken: "Add a blank") { addAtCursor() }
            }
        ) {
            form
        }
        .ask($adding) {
            NameDialog("What goes into the blank?", start: "", placeholder: "branch", hint: "A word for it, like branch or file.", confirm: "Add", onDismiss: { adding = false }, onName: { named($0) })
        }
    }

    private var title: String {
        if !d.id.isEmpty { return "Change snippet" }
        return d.fromId.isEmpty ? "New snippet" : "Your own version"
    }

    private var wrong: String? {
        if check.fine { return nil }
        if d.line.stripped.isEmpty { return "Type a command first" }
        if d.title.stripped.isEmpty { return "Give it a title first" }
        if let why = check.lineProblem { return why }
        if let b = check.blankProblems.min(by: { $0.key < $1.key }) { return "\(b.key): \(b.value)" }
        return check.otherProblem ?? "Something is missing"
    }

    private func edit<T>(_ path: WritableKeyPath<SnippetDraft, T>) -> Binding<T> {
        Binding(get: { d[keyPath: path] }, set: { value in
            var new = d
            new[keyPath: path] = value
            onChange(new)
        })
    }

    private func addAtCursor() {
        if let field = fieldInUse() {
            into = CaretPlace(field: field, range: field.selectedTextRange)
        } else {
            into = nil
        }
        adding = true
    }

    private func named(_ name: String) {
        adding = false
        let id = blankId(name)
        guard !id.isEmpty else { return }
        let blank = "{\(id)}"
        guard let place = into else { return append(blank) }
        into = nil
        // The field has the keyboard again only once the question is gone.
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.45) {
            if !place.type(blank) { append(blank) }
        }
    }

    private func append(_ blank: String) {
        let head = d.line.stripped
        edit(\.line).wrappedValue = head.isEmpty ? blank : "\(head) \(blank)"
    }

    private func change(_ blank: BlankDraft) {
        edit(\.blanks).wrappedValue = check.blanks.map { $0.id == blank.id ? blank : $0 }
    }

    @ViewBuilder private var form: some View {
        if d.id.isEmpty, !d.fromId.isEmpty { BodyText("Saved with your snippets. The one it came from stays as it is.", goatty.muted.c) }
        Field(
            edit(\.line), "Command", placeholder: "git switch {branch}", hint: check.blanks.isEmpty ? "A word in braces is a blank to fill in." : nil,
            error: check.lineProblem, lines: 2, mono: true
        )
        QuietButton("Add a blank", .braces) {
            into = nil
            adding = true
        }
        Field(edit(\.title), "Title", placeholder: "Switch to a branch")
        if let why = check.otherProblem { NoticeCard(goatty.warningTone, why, icon: .triangleAlert) }
        if !check.blanks.isEmpty {
            SectionTitle("Blanks")
            ForEach(check.blanks, id: \.id) { b in
                BlankRows(b: b, problem: check.blankProblems[b.id]) { change($0) }
            }
        }
        SectionTitle("To find it again")
        Field(edit(\.description), "Description", hint: "Only if you want one.")
        RowGroup {
            TextsRow(title: "Topics", detail: nil, add: "Add a topic", placeholder: topics.first ?? "git", now: d.tags, onChange: { edit(\.tags).wrappedValue = $0 })
        }
        if !d.id.isEmpty {
            RowGroup {
                SwitchItem("Show it in the terminal", "Off: it stays in this list only", on: d.enabled) { edit(\.enabled).wrappedValue = $0 }
            }
        }
    }
}

/// What can be said about one blank, folded away until somebody wants to.
private struct BlankRows: View {
    let b: BlankDraft
    let problem: String?
    let onChange: (BlankDraft) -> Void
    @State private var open = false

    private var about: String {
        var said: [String] = []
        if let kind = BLANK_KINDS.first(where: { $0.value == b.kind }) { said.append(kind.label) }
        if !b.default.stripped.isEmpty { said.append("starts as \(b.default)") }
        if b.optional { said.append("may stay empty") }
        if !b.suggest.stripped.isEmpty { said.append("suggestions") }
        return said.joined(separator: ", ")
    }

    private func edit<T>(_ path: WritableKeyPath<BlankDraft, T>) -> Binding<T> {
        Binding(get: { b[keyPath: path] }, set: { value in
            var new = b
            new[keyPath: path] = value
            onChange(new)
        })
    }

    var body: some View {
        let shown = open || problem != nil
        RowGroup {
            Item(b.label, about, icon: .braces, iconTint: goatty.accentText.c, onClick: { open.toggle() })
                .trailing {
                    if problem != nil { Glyph(.triangleAlert, "Has a problem", size: 18, tint: goatty.warning.c) }
                    Glyph(open ? .chevronUp : .chevronDown, size: 18, tint: goatty.faint.c)
                }
            if shown { details }
        }
        .animation(.easeOut(duration: 0.2), value: shown)
    }

    @ViewBuilder private var details: some View {
        ChoiceRow("What it is", BLANK_KINDS, chosen: b.kind) { edit(\.kind).wrappedValue = $0 }
        if b.kind == .choice {
            TextsRow(title: "The list", detail: nil, add: "Add one", placeholder: "staging", now: b.choices, onChange: { edit(\.choices).wrappedValue = $0 })
        }
        texts
        if b.kind != .flag {
            SwitchItem("May stay empty", on: b.optional) { edit(\.optional).wrappedValue = $0 }
        }
    }

    private var texts: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let problem { BodyText(problem, goatty.warningTone.front) }
            Field(edit(\.label), "Name to show")
            if b.kind == .flag {
                Field(edit(\.on), "Text if yes", placeholder: "--force", mono: true)
            } else {
                Field(edit(\.`default`), "Starts as", hint: "Filled in already, to be changed.", mono: true)
            }
            if b.kind != .flag && b.kind != .choice {
                Field(edit(\.suggest), "Suggestions from", placeholder: "git branch", hint: "A command on the host whose lines are offered.", mono: true)
            }
        }
        .padding(.horizontal, 16).padding(.top, 10).padding(.bottom, 14).frame(maxWidth: .infinity, alignment: .leading).tile()
    }
}
