import SwiftUI

// Snippets over the terminal. They take the place of the key bar, right above
// the keyboard if that's open, so the command and the prompt it goes to are
// both to see.

/// The frame of what lies in the key bar's place.
private struct Panel<Content: View>: View {
    var height: CGFloat?
    @ViewBuilder let content: Content

    var body: some View {
        let shape = UnevenRoundedRectangle(topLeadingRadius: 18, topTrailingRadius: 18, style: .continuous)
        VStack(alignment: .leading, spacing: 0) { content }
            .padding(.top, 8).frame(maxWidth: .infinity).frame(height: height, alignment: .top)
            .background(goatty.dialog.c).clipShape(shape)
            .overlay { shape.stroke(goatty.border.c, lineWidth: 1).allowsHitTesting(false) }
    }
}

struct SnippetActions {
    var pick: (SnippetRow) -> Void = { _ in }
    var copy: (SnippetRow) -> Void = { _ in }
    var edit: (SnippetRow) -> Void = { _ in }
    var pin: (SnippetRow) -> Void = { _ in }
    var new: () -> Void = {}
    var saveTyped: (() -> Void)?
    var close: () -> Void = {}
}

/// All of them, those used last first. `typing`: somebody is at the keyboard and goes on typing.
struct SnippetPicker: View {
    private let setup: HostSetup?
    private let height: CGFloat
    private let typing: Bool
    private let does: SnippetActions
    @State private var query: String
    @State private var topic: String?
    @State private var chosen = 0

    init(setup: HostSetup?, height: CGFloat, typing: Bool, does: SnippetActions, start: String = "") {
        self.setup = setup
        self.height = height
        self.typing = typing
        self.does = does
        _query = State(initialValue: start)
    }

    var body: some View {
        let all = (setup?.snippets ?? []).filter { $0.enabled }
        let shown = matching(all, query: query, topic: topic)
        Panel(height: height) {
            HStack(spacing: 4) {
                FilterField($query, "Search snippets", first: typing) {
                    if shown.indices.contains(chosen) { does.pick(shown[chosen]) }
                }
                IconAction(.x, "Close the snippets", tint: goatty.text.c, action: does.close)
            }
            .padding(.leading, 12).padding(.trailing, 4)
            Topics(all: topics(all), chosen: topic) { topic = $0 }.padding(.horizontal, 12).padding(.vertical, 8)
            if all.isEmpty && setup?.state != .ready {
                none
            } else {
                list(shown)
            }
        }
        .onKeyPress(.downArrow) {
            chosen = min(chosen + 1, max(shown.count - 1, 0))
            return .handled
        }
        .onKeyPress(.upArrow) {
            chosen = max(chosen - 1, 0)
            return .handled
        }
        .onKeyPress(.escape) {
            does.close()
            return .handled
        }
        .onChange(of: query) { chosen = 0 }
        .onChange(of: topic) { chosen = 0 }
    }

    private var why: String {
        if case .failed(let why)? = setup?.state { return why }
        return "They come from the host, which isn't connected."
    }

    @ViewBuilder private var none: some View {
        if setup == nil || setup?.state == .loading {
            Waiting(what: "Looking for snippets")
        } else {
            EmptyNote(.braces, "No snippets here", why)
        }
    }

    /// A list in the order one needs it: used last, one's own, then the rest.
    private func recent(_ shown: [SnippetRow]) -> [SnippetRow] {
        guard query.stripped.isEmpty, topic == nil else { return [] }
        let used = shown.filter { $0.recent != nil }.sorted { ($0.recent ?? 0) < ($1.recent ?? 0) }
        return Array(used.prefix(4))
    }

    private func list(_ shown: [SnippetRow]) -> some View {
        let last = recent(shown)
        let taken = Set(last)
        let rest = shown.filter { !taken.contains($0) }
        return ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 2) {
                    Color.clear.frame(height: 0).id("top")
                    if shown.isEmpty { EmptyNote(.search, "Nothing found") }
                    if !query.stripped.isEmpty {
                        group(shown, key: { $0.key }) { s in
                            PickedRow(s: s, chosen: shown.firstIndex(of: s) == chosen, does: does)
                        }
                    } else {
                        if !last.isEmpty {
                            SectionTitle("Used last").padding(.bottom, 6)
                            group(last, key: { "recent " + $0.key }) { s in PickedRow(s: s, chosen: false, does: does) }
                        }
                        ForEach(bySource(rest)) { b in
                            SectionTitle(b.id ?? "Yours").padding(.bottom, 6)
                            group(b.items, key: { $0.key }) { s in PickedRow(s: s, chosen: false, does: does) }
                        }
                    }
                    if setup?.state == .ready { more }
                }
                .padding(.horizontal, 12).padding(.bottom, 12)
            }
            // Whoever looks through the list needs the room more than the keys.
            .scrollDismissesKeyboard(.immediately)
            .onChange(of: query) { proxy.scrollTo("top", anchor: .top) }
            .onChange(of: topic) { proxy.scrollTo("top", anchor: .top) }
        }
    }

    private var more: some View {
        RowGroup {
            Item("New snippet", icon: .plus, onClick: does.new)
            if let save = does.saveTyped {
                Item("Save what you typed", "As a snippet", icon: .bookmarkPlus, onClick: save)
            }
        }
        .padding(.top, 14)
    }
}

private struct PickedRow: View {
    let s: SnippetRow
    let chosen: Bool
    let does: SnippetActions
    @State private var menu = false

    var body: some View {
        SnippetItem(s: s, onClick: { does.pick(s) }, onLongClick: { menu = true }) {
            IconAction(.ellipsis, "More for \(s.title)") { menu = true }
                .dropdown($menu) {
                    MenuItem("Copy", .copy) { does.copy(s) }
                    MenuItem(s.source == nil ? "Change it" : "Make your own version", .pencil) { does.edit(s) }
                    MenuItem("Put on the key bar", .command) { does.pin(s) }
                }
        }
        .overlay {
            if chosen { RoundedRectangle(cornerRadius: 6).strokeBorder(goatty.accent.c, lineWidth: 1.5).allowsHitTesting(false) }
        }
    }
}

// ---- filling in ----

/// The blanks of a command, one after the other. `cwd`: where the terminal is,
/// for the host's suggestions. `most`: how high it may get.
struct FillPanel: View {
    fileprivate let f: any FillingProtocol
    fileprivate let cwd: String?
    fileprivate let most: CGFloat
    fileprivate let onBack: () -> Void
    fileprivate let onClose: () -> Void
    fileprivate let startAt: Int
    fileprivate let onPlace: ([String: String], Bool) -> Void

    init(
        f: any FillingProtocol, cwd: String?, most: CGFloat, onBack: @escaping () -> Void = {}, onClose: @escaping () -> Void = {}, startAt: Int = 0,
        onPlace: @escaping ([String: String], Bool) -> Void = { _, _ in }
    ) {
        self.f = f
        self.cwd = cwd
        self.most = most
        self.onBack = onBack
        self.onClose = onClose
        self.startAt = startAt
        self.onPlace = onPlace
    }

    var body: some View {
        // Another command starts with nothing filled in.
        FillBody(of: self).id(ObjectIdentifier(f as AnyObject))
    }
}

private struct FillBody: View {
    private let of: FillPanel
    @State private var answers: [String: String] = [:]
    @State private var at: Int
    /// The field that was left with something wrong in it, which is the time to say so.
    @State private var saidFor: String?
    /// The buttons change when the last blank comes. A tap meant for "Next" mustn't insert.
    @State private var settled = true
    @State private var above: CGFloat = 0
    @State private var below: CGFloat = 0

    init(of: FillPanel) {
        self.of = of
        _at = State(initialValue: of.startAt)
    }

    /// The fields, and the answers with what's filled in from the start.
    private func filled() -> ([FillField], [String: String]) {
        var all = answers
        var fields = of.f.fields(answers: all)
        start(fields, &all)
        fields = of.f.fields(answers: all)
        start(fields, &all)
        return (fields, all)
    }

    private func start(_ fields: [FillField], _ all: inout [String: String]) {
        for x in fields where all[x.id] == nil {
            all[x.id] = x.kind == .flag && x.default.isEmpty ? "no" : x.default
        }
    }

    var body: some View {
        let now = filled()
        if !now.0.isEmpty { panel(now.0, now.1) }
    }

    private func panel(_ fields: [FillField], _ all: [String: String]) -> some View {
        let f = of.f
        let i = min(max(at, 0), fields.count - 1)
        let field = fields[i]
        let last = at >= fields.count - 1
        let problem = f.check(field: field.id, text: all[field.id] ?? "")
        let fine = fields.allSatisfy { f.check(field: $0.id, text: all[$0.id] ?? "") == nil }
        let next: () -> Void = {
            if problem != nil {
                saidFor = field.id
            } else if !last {
                at = i + 1
            } else if fine {
                of.onPlace(all, false)
            }
        }
        return Panel {
            VStack(alignment: .leading, spacing: 0) {
                head(i, fields.count)
                CommandLine(parts: f.preview(answers: all, current: field.id), lines: 3) { id in
                    if let n = fields.firstIndex(where: { $0.id == id }) { at = n }
                }
                .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 12).padding(.vertical, 10).plate(goatty.inset.c).padding(.horizontal, 12)
            }
            .measure { above = $0.height }
            answer(field, all, problem: saidFor == field.id ? problem : nil, i: i, last: last, next: next)
            buttons(all, last: last, fine: fine, wrong: problem != nil, next: next)
                .padding(.horizontal, 12).padding(.top, 8).padding(.bottom, 10)
                .measure { below = $0.height }
        }
        .onChange(of: field.id) { saidFor = nil }
        .task(id: last) {
            settled = !last || fields.count == 1
            if !settled { try? await Task.sleep(for: .milliseconds(400)) }
            settled = true
        }
    }

    private func answer(_ field: FillField, _ all: [String: String], problem: String?, i: Int, last: Bool, next: @escaping () -> Void) -> some View {
        Answer(
            f: of.f, field: field, answers: all, now: all[field.id] ?? "", cwd: of.cwd, problem: problem, last: last, room: of.most - above - below - 8,
            onChange: {
                saidFor = nil
                answers[field.id] = $0
            },
            onNext: next,
            onPicked: {
                answers[field.id] = $0
                if !last { at = i + 1 }
            }
        )
        .id(field.id)
    }

    private func place(_ all: [String: String], run: Bool) {
        if settled { of.onPlace(all, run) }
    }

    private func buttons(_ all: [String: String], last: Bool, fine: Bool, wrong: Bool, next: @escaping () -> Void) -> some View {
        HStack(spacing: 8) {
            if !of.f.isSnippet() {
                if !last { QuietButton("Next", .arrowRight, wide: true, action: next) }
                PrimaryButton("Run", .play, wide: true, enabled: fine) { place(all, run: true) }
            } else if !last {
                QuietButton("Insert", .textCursorInput, wide: true, enabled: fine) { place(all, run: false) }
                PrimaryButton("Next", .arrowRight, wide: true, enabled: !wrong, action: next)
            } else {
                // What deletes something is read once more at the prompt.
                if !of.f.deletes() { QuietButton("Run", .play, wide: true, enabled: fine) { place(all, run: true) } }
                PrimaryButton("Insert", .textCursorInput, wide: true, enabled: fine) { place(all, run: false) }
            }
        }
    }

    private func head(_ i: Int, _ count: Int) -> some View {
        HStack(spacing: 0) {
            IconAction(.arrowLeft, "Back", tint: goatty.text.c) {
                if at > 0 { at = i - 1 } else { of.onBack() }
            }
            Text(of.f.title()).style(.titleMedium, goatty.text.c).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading).accessibilityAddTraits(.isHeader)
            if count > 1 { Text("\(i + 1) of \(count)").style(.labelLarge, goatty.muted.c).padding(.horizontal, 6) }
            IconAction(.x, "Close", tint: goatty.text.c, action: of.onClose)
        }
        .padding(.horizontal, 4)
    }
}

/// One blank: what's typed, and what there is to pick.
private struct Answer: View {
    let f: any FillingProtocol
    let field: FillField
    let answers: [String: String]
    let now: String
    let cwd: String?
    let problem: String?
    let last: Bool
    /// How high all of this may get.
    let room: CGFloat
    let onChange: (String) -> Void
    let onNext: () -> Void
    let onPicked: (String) -> Void

    @State private var offered: Suggested?
    /// Nil: nothing was typed yet.
    @State private var typed: String?
    @State private var selected = false
    @State private var above: CGFloat = 0
    @State private var rowsHeight: CGFloat = 0
    @FocusState private var focused: Bool

    private var fixed: Bool { field.kind == .flag || !field.choices.isEmpty }
    /// Several values are put together below; what's typed then only looks for them.
    private var several: Bool { field.multiple && (!field.choices.isEmpty || field.suggests) }
    private var picked: [String] { now.split(separator: "\n").map { String($0) } }
    private var text: String { typed ?? (several ? "" : now) }
    private var waiting: Bool { field.suggests && offered == nil || offered?.pending == true }

    /// Until something else was typed, everything is still possible.
    private var rows: [Suggestion] {
        let all = field.choices.isEmpty ? offered?.items ?? [] : field.choices
        let t = text.stripped
        if t.isEmpty || t == field.default || all.contains(where: { $0.value == t }) { return all }
        let wanted = t.lowercased()
        return all.filter { r in
            let words = "\(r.value) \(r.label ?? "") \(r.detail ?? "")"
            return words.lowercased().contains(wanted)
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 0) {
                heading
                if field.kind == .flag {
                    flags
                } else {
                    if field.choices.isEmpty { input }
                    note
                    if waiting { Waiting(what: "Looking on the host") }
                }
            }
            .measure { above = $0.height }
            if field.kind != .flag && !waiting && !rows.isEmpty { list }
        }
        .task { await look() }
    }

    private func look() async {
        if fixed { return }
        let others = answers.filter { $0.key != field.id }
        // It may still be looking.
        for wait in [600, 1200, 2500, 5000, 0] {
            let found = await offMain { [f, id = field.id, cwd] in f.suggest(field: id, answers: others, cwd: cwd) }
            if Task.isCancelled { return }
            offered = found
            if !found.pending || wait == 0 { return }
            try? await Task.sleep(for: .milliseconds(wait))
            if Task.isCancelled { return }
        }
    }

    private var heading: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 8) {
                Text(field.label).style(.titleSmall, goatty.text.c)
                if field.optional { Text("may stay empty").style(.bodySmall, goatty.faint.c) }
            }
            if !field.help.stripped.isEmpty { Text(field.help).style(.bodySmall, goatty.muted.c) }
        }
        .padding(.horizontal, 16).padding(.top, 12)
    }

    private var flags: some View {
        RowGroup {
            ChoiceItem("Yes", selected: now == "yes") { onPicked("yes") }
            ChoiceItem("No", selected: now == "no") { onPicked("no") }
        }
        .padding(.horizontal, 12).padding(.vertical, 8)
    }

    @ViewBuilder private var note: some View {
        if let said = problem ?? offered?.note {
            Text(said).style(.bodySmall, problem != nil ? goatty.dangerTone.front : goatty.muted.c).padding(.horizontal, 16).padding(.top, 6)
        }
    }

    private var keyboard: UIKeyboardType {
        switch field.kind {
        // With a minus and a way to the next field.
        case .integer, .number: return .numbersAndPunctuation
        case .path, .folder: return .URL
        default: return .default
        }
    }

    private var input: some View {
        // What can only be picked needs no keyboard.
        let lines = field.multiple && !several
        let hint = field.strict || several ? "Search" : field.placeholder
        let value = Binding<String>(get: { text }, set: { new in
            let changed = new != text
            typed = new
            if changed && !several { onChange(new) }
        })
        return HStack(spacing: 0) {
            TextField("", text: value, prompt: Text(hint).foregroundStyle(goatty.faint.c), axis: lines ? .vertical : .horizontal)
                .lineLimit(lines ? 1...4 : 1...1)
                .style(.bodyLarge, goatty.text.c, mono: true).tint(goatty.accent.c)
                .keyboardType(keyboard).textInputAutocapitalization(.never).autocorrectionDisabled()
                .submitLabel(lines ? .return : last ? .done : .next)
                .focused($focused).onSubmit { submit() }.accessibilityLabel(field.label).padding(.vertical, 8)
            if !text.isEmpty {
                IconAction(.x, "Clear") {
                    typed = ""
                    if !several { onChange("") }
                }
            } else {
                Spacer().frame(width: 14)
            }
        }
        .padding(.leading, 14).frame(minHeight: 50).plate(goatty.field.c)
        .overlay { RoundedRectangle(cornerRadius: Round.medium, style: .continuous).strokeBorder(problem != nil ? goatty.danger.c : goatty.accent.c, lineWidth: 1) }
        .padding(.horizontal, 12).padding(.top, 8)
        .contentShape(.rect).onTapGesture { focused = true }
        .onAppear { if !field.strict { DispatchQueue.main.async { focused = true } } }
        // What's there is replaced by typing.
        .onReceive(NotificationCenter.default.publisher(for: UITextField.textDidBeginEditingNotification)) { n in
            guard !selected else { return }
            selected = true
            let editing = n.object as? UITextField
            DispatchQueue.main.async { editing?.selectAll(nil) }
        }
    }

    private func submit() {
        let t = text.stripped
        if several && !t.isEmpty && !field.strict {
            var seen = Set<String>()
            let all = (picked + [t]).filter { seen.insert($0).inserted }
            onChange(all.joined(separator: "\n"))
            typed = ""
        } else {
            onNext()
        }
        // The keyboard stays. If another field comes, it asks for it itself.
        DispatchQueue.main.async { focused = true }
    }

    @ViewBuilder private var list: some View {
        let all = rows
        let available = max(room - above - 8, 60)
        if all.count > 12 {
            ScrollView {
                LazyVStack(spacing: 2) { group(all, key: { $0.value }) { r in row(r) } }.padding(.horizontal, 12)
            }
            .frame(height: available).padding(.top, 8)
        } else {
            // As high as it is, and no more.
            ScrollView {
                VStack(spacing: 2) { group(all, key: { $0.value }) { r in row(r) } }.padding(.horizontal, 12).measure { rowsHeight = $0.height }
            }
            .frame(height: min(max(rowsHeight, 1), available)).padding(.top, 8)
        }
    }

    private func chosen(_ r: Suggestion) -> Bool { several ? picked.contains(r.value) : r.value == now }

    @ViewBuilder private func row(_ r: Suggestion) -> some View {
        let on = chosen(r)
        let item = Item(r.label ?? r.value, r.detail, detailLines: 1, on: on, onClick: { tap(r) })
        if several {
            item.trailing { box(on) }
        } else {
            item
        }
    }

    private func tap(_ r: Suggestion) {
        if several {
            let all = chosen(r) ? picked.filter { $0 != r.value } : picked + [r.value]
            onChange(all.joined(separator: "\n"))
        } else {
            typed = r.value
            onPicked(r.value)
        }
    }

    private func box(_ on: Bool) -> some View {
        Glyph(.check, size: 14, tint: goatty.onAccent.c).opacity(on ? 1 : 0)
            .frame(width: 20, height: 20).background(on ? goatty.accent.c : .clear, in: .round(4))
            .overlay { RoundedRectangle(cornerRadius: 4, style: .continuous).strokeBorder(on ? goatty.accent.c : goatty.muted.c, lineWidth: 2) }
            .padding(.trailing, 6)
    }
}
