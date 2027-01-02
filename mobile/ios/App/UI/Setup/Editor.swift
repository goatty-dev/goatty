import SwiftUI

/// What a shell needs and a phone's keyboard hides.
private let SHELL_SIGNS = ["|", "-", "$", "\"", "'", "~", "/", "&&", ">", "*", "(", ")", "\\", ";", "<", "=", "`", "#"]

/// A page where one thing is written and then saved. Above the keyboard are the
/// signs of a shell, and saving stays in reach.
///
/// `changed`: something would be lost by going back. `wrong`: what has to be done
/// before it can be saved. `name`: what it's called in the question before
/// deleting it. `keys`: before the signs.
struct EditorPage<Keys: View, Actions: View, Content: View>: View {
    private let title: String
    private let changed: Bool
    private let wrong: String?
    private let onBack: () -> Void
    private let onSave: () -> Void
    private let onDelete: (() -> Void)?
    private let name: String
    private let label: String
    private let keys: (Signs) -> Keys
    private let actions: () -> Actions
    private let content: () -> Content

    @Environment(\.saveFor) private var whom: SaveTo?
    @State private var signs = Signs()
    /// Save was tapped too early, which is the time to say what's missing.
    @State private var asked = false
    @State private var leaving = false
    @State private var deleting = false

    init(
        title: String, changed: Bool, wrong: String?, onBack: @escaping () -> Void, onSave: @escaping () -> Void, onDelete: (() -> Void)? = nil, name: String = "this", label: String = "Save",
        @ViewBuilder keys: @escaping (Signs) -> Keys, @ViewBuilder actions: @escaping () -> Actions, @ViewBuilder content: @escaping () -> Content
    ) {
        self.title = title
        self.changed = changed
        self.wrong = wrong
        self.onBack = onBack
        self.onSave = onSave
        self.onDelete = onDelete
        self.name = name
        self.label = label
        self.keys = keys
        self.actions = actions
        self.content = content
    }

    var body: some View {
        Page(title, onBack: { back() }) { content() }
            .actions {
                actions()
                if onDelete != nil { IconAction(.trash, "Delete") { deleting = true } }
            }
            .bottom { foot }
            .wayBack(changed) { leaving = true }
            .environment(\.signs, signs)
            .onChange(of: wrong) { if wrong == nil { asked = false } }
            .ask($leaving) {
                Ask("Leave without saving?", confirm: "Leave", danger: true, dismiss: "Keep writing", onConfirm: {
                    leaving = false
                    onBack()
                }, onDismiss: { leaving = false }) {
                    BodyText("What you changed is lost.")
                }
            }
            .ask($deleting) {
                Ask("Delete \(name)?", confirm: "Delete", danger: true, onConfirm: {
                    deleting = false
                    onDelete?()
                }, onDismiss: { deleting = false }) {
                    BodyText(goes + "You can undo it right after.")
                }
            }
    }

    private var goes: String {
        guard let whom else { return "" }
        return "It goes for \(whom.words). "
    }

    /// In full, and for the button next to the keyboard's signs.
    private var whole: String {
        guard let whom, label == "Save" else { return label }
        return "Save for \(whom.words)"
    }

    private var brief: String {
        guard let whom, label == "Save" else { return label }
        return "Save for \(whom.short)"
    }

    private func back() {
        if changed { leaving = true } else { onBack() }
    }

    private func save() {
        guard let wrong else { return onSave() }
        asked = true
        UIAccessibility.post(notification: .announcement, argument: wrong)
    }

    private var foot: some View {
        VStack(spacing: 0) {
            if asked, let wrong {
                HStack(spacing: 8) {
                    Glyph(.info, size: 18, tint: goatty.warning.c)
                    Text(wrong).style(.bodyMedium, goatty.text.c)
                    Spacer(minLength: 0)
                }
                .padding(.bottom, 10)
            }
            if signs.shown {
                HStack(spacing: 8) {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 4) {
                            keys(signs)
                            ForEach(SHELL_SIGNS, id: \.self) { s in
                                SignKey(label: s) { signs.type(s) }
                            }
                        }
                    }
                    .clipShape(.round(Round.medium))
                    PrimaryButton(brief, nil) { save() }
                }
            } else {
                PrimaryButton(whole, .save, wide: true) { save() }
            }
        }
    }
}

extension EditorPage where Actions == EmptyView {
    init(
        title: String, changed: Bool, wrong: String?, onBack: @escaping () -> Void, onSave: @escaping () -> Void, onDelete: (() -> Void)? = nil, name: String = "this", label: String = "Save",
        @ViewBuilder keys: @escaping (Signs) -> Keys, @ViewBuilder content: @escaping () -> Content
    ) {
        self.init(title: title, changed: changed, wrong: wrong, onBack: onBack, onSave: onSave, onDelete: onDelete, name: name, label: label, keys: keys, actions: { EmptyView() }, content: content)
    }
}

extension EditorPage where Keys == EmptyView {
    init(
        title: String, changed: Bool, wrong: String?, onBack: @escaping () -> Void, onSave: @escaping () -> Void, onDelete: (() -> Void)? = nil, name: String = "this", label: String = "Save",
        @ViewBuilder actions: @escaping () -> Actions, @ViewBuilder content: @escaping () -> Content
    ) {
        self.init(title: title, changed: changed, wrong: wrong, onBack: onBack, onSave: onSave, onDelete: onDelete, name: name, label: label, keys: { _ in EmptyView() }, actions: actions, content: content)
    }
}

extension EditorPage where Keys == EmptyView, Actions == EmptyView {
    init(
        title: String, changed: Bool, wrong: String?, onBack: @escaping () -> Void, onSave: @escaping () -> Void, onDelete: (() -> Void)? = nil, name: String = "this", label: String = "Save",
        @ViewBuilder content: @escaping () -> Content
    ) {
        self.init(title: title, changed: changed, wrong: wrong, onBack: onBack, onSave: onSave, onDelete: onDelete, name: name, label: label, keys: { _ in EmptyView() }, actions: { EmptyView() }, content: content)
    }
}

/// A key above the keyboard. With an icon it does something, without one it types its label.
struct SignKey: View {
    let label: String
    var icon: Icon?
    var spoken: String?
    let onClick: () -> Void

    var body: some View {
        Button(action: onClick) {
            HStack(spacing: 6) {
                if let icon { Glyph(icon, size: 16, tint: goatty.accentText.c) }
                Text(verbatim: label).style(.labelLarge, icon != nil ? goatty.accentText.c : goatty.text.c, mono: icon == nil).lineLimit(1)
            }
            .padding(.horizontal, 10).frame(minWidth: 42, minHeight: 44).plate(goatty.control.c, Round.small).contentShape(.rect)
        }
        .buttonStyle(Pressed(radius: Round.small)).accessibilityLabel(spoken ?? label)
    }
}

// ---- lists ----

private struct GroupedRow<ID: Hashable>: Identifiable {
    let id: ID
    let at: Int
}

/// Rows of a `RowGroup` of which only those on screen exist: in a `LazyVStack(spacing: 2)`.
/// `chosen`: the one the Return key takes.
@MainActor func group<T, K: Hashable, Row: View>(_ items: [T], key: (T) -> K, chosen: Int? = nil, @ViewBuilder row: @escaping (T) -> Row) -> some View {
    let rows = items.indices.map { GroupedRow(id: key(items[$0]), at: $0) }
    return ForEach(rows) { r in
        RowGroupPart(first: r.at == 0, last: r.at == items.count - 1, chosen: r.at == chosen) { row(items[r.at]) }
    }
}

/// Those of a list that have something in common.
struct Bucket<K: Hashable, T>: Identifiable {
    let id: K
    var items: [T]
}

extension Array {
    /// In the order in which each group shows up first.
    func bucketed<K: Hashable>(by key: (Element) -> K) -> [Bucket<K, Element>] {
        var all: [Bucket<K, Element>] = []
        var places: [K: Int] = [:]
        for x in self {
            let k = key(x)
            if let i = places[k] {
                all[i].items.append(x)
            } else {
                places[k] = all.count
                all.append(Bucket(id: k, items: [x]))
            }
        }
        return all
    }
}

extension String {
    /// Without the space around it.
    var stripped: String { trimmingCharacters(in: .whitespacesAndNewlines) }
}

// ---- commands ----

/// A command with its blanks to see. With `onBlank` a touch goes to one.
@MainActor func lineOf(_ parts: [PreviewPart], onBlank: ((String) -> Void)? = nil, style: Style = .bodyMedium) -> AttributedString {
    let bold = style.mono.weight(.bold)
    var line = AttributedString()
    for p in parts {
        // A little air inside, and a blank never breaks in two.
        let boxed = p.kind == .blank || p.kind == .current
        let text = boxed ? "\u{a0}" + p.text.replacingOccurrences(of: " ", with: "\u{a0}") + "\u{a0}" : p.text
        var part = AttributedString(text)
        switch p.kind {
        case .text:
            break
        case .value:
            part.foregroundColor = goatty.accentText.c
            part.font = bold
        case .blank:
            part.foregroundColor = goatty.accentText.c
            part.backgroundColor = goatty.accentSoft.c
        case .current:
            part.foregroundColor = goatty.onAccent.c
            part.backgroundColor = goatty.accent.c
            part.font = bold
        }
        // The one being filled in needs no way to it, and a link would take its color.
        if onBlank != nil, p.kind != .current, let id = p.blank?.addingPercentEncoding(withAllowedCharacters: .alphanumerics) {
            part.link = URL(string: "blank:" + id)
        }
        line.append(part)
    }
    return line
}

struct CommandLine: View {
    let parts: [PreviewPart]
    var lines = 1
    var style: Style = .bodyMedium
    var onBlank: ((String) -> Void)?

    var body: some View {
        let text = Text(lineOf(parts, onBlank: onBlank, style: style)).style(style, goatty.muted.c, mono: true).lineLimit(lines).truncationMode(.tail)
        if let onBlank {
            text.tint(goatty.accentText.c).environment(\.openURL, OpenURLAction { url in
                if let id = String(url.absoluteString.dropFirst("blank:".count)).removingPercentEncoding { onBlank(id) }
                return .handled
            })
        } else {
            text
        }
    }
}

// ---- the host the pages are about ----

extension AppState {
    /// What's known of the shells of `setupHost`.
    var shownSetup: HostSetup? { setupHost.flatMap { core.setups[$0] } }
}

extension View {
    /// Has the core read how the shells of `setupHost` are set up, for pages that aren't a `HostPage`.
    func loadingSetup(_ state: AppState) -> some View { modifier(LoadingSetup(state: state)) }
}

private struct LoadingSetup: ViewModifier {
    let state: AppState

    func body(content: Content) -> some View {
        let host = state.core.hosts.of(state.setupHost)
        let id = host?.host.id
        let there = host?.phase == .connected
        content.task(id: [id ?? "", there ? "there" : ""]) {
            if let id { state.edit { [core = state.core] in core.app.loadSetup(host: id) } }
        }
    }
}
