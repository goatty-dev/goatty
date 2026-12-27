import SwiftUI

/// Something to find, and what picking it does.
struct Entry {
    let kind: String
    let name: String
    let detail: String?
    /// Found by these too.
    let words: [String]
    let icon: Icon
    let program: ProgramIcon?
    /// A host's own color.
    let tint: UInt32?
    /// The workspace it is, for its sign.
    let workspace: String?
    let go: () -> Void

    init(kind: String, name: String, detail: String? = nil, words: [String] = [], icon: Icon = .terminal, program: ProgramIcon? = nil, tint: UInt32? = nil, workspace: String? = nil, go: @escaping () -> Void = {}) {
        self.kind = kind
        self.name = name
        self.detail = detail
        self.words = words
        self.icon = icon
        self.program = program
        self.tint = tint
        self.workspace = workspace
        self.go = go
    }
}

/// What the search knows, with what's needed most first.
@MainActor func entries(_ state: AppState, what: Finder, hosts: [HostView], ws: WorkspaceView?, start: StartView) -> [Entry] {
    var all: [Entry] = []
    let named = { (id: String) -> String in
        guard let h = hosts.first(where: { $0.host.id == id }) else { return "" }
        return hosts.nameOf(h.host)
    }
    let inTerminal = state.top == .terminal && ws != nil

    if what == .everything, let ws {
        let names = tabNames(ws.tabs)
        for (i, t) in ws.tabs.enumerated() {
            if inTerminal && t.id == ws.active { continue }
            var place: [String] = []
            if ws.hosts.count > 1 { place.append(named(t.hostId)) }
            if let cwd = t.front?.cwd { place.append(shortPath(cwd)) }
            var words: [String] = t.panes.flatMap { p -> [String] in
                let said: [String?] = [p.title, p.process, p.cwd]
                return said.compactMap { $0 }
            }
            words.append(named(t.hostId))
            let tab = t.id
            all.append(Entry(kind: "Tab", name: names[i], detail: place.joined(separator: ", "), words: words, program: t.front?.icon ?? .terminal) {
                state.act(.selectTab(tab: tab))
                state.go(.terminal)
            })
        }
    }
    if what == .everything {
        for r in start.running {
            var place = [named(r.hostId)]
            if let cwd = r.cwd { place.append(shortPath(cwd)) }
            let said: [String?] = [r.process, r.cwd]
            all.append(Entry(kind: "Running", name: r.label, detail: place.joined(separator: ", "), words: said.compactMap { $0 }, program: r.icon) {
                state.open(.session(host: r.hostId, session: r.session))
            })
        }
    }
    if what != .hosts {
        for w in start.workspaces {
            if what == .everything && inTerminal && w.uid == ws?.uid { continue }
            all.append(Entry(kind: "Workspace", name: w.name, detail: w.hosts.map { named($0.hostId) }.joined(separator: ", "), workspace: w.uid) {
                if inTerminal { state.open(.workspace(uid: w.uid, tab: nil)) } else { state.look(w.uid) }
            })
        }
    }
    if what == .workspaces {
        all.append(Entry(kind: "", name: "New workspace", icon: .plus) { _ = state.does("new_workspace") })
        all.append(Entry(kind: "", name: "Start screen", icon: .house) { state.goTo(.home) })
    }
    if what != .workspaces {
        for h in hosts.sorted(by: { $0.host.lastUsed > $1.host.lastUsed }) {
            let id = h.host.id
            // Into the workspace that's open; the host becomes a part of it.
            all.append(Entry(kind: what == .hosts ? "" : "New shell", name: hosts.nameAbove(h.host, \.route), detail: h.host.route, words: ["shell host ssh"], icon: h.icon(), tint: h.color) {
                state.open(inTerminal ? .addHost(host: id) : .shell(host: id, cwd: nil))
            })
        }
    }
    if what == .hosts { all.append(Entry(kind: "", name: "Add a host", icon: .plus) { state.go(.addHost) }) }
    if what == .everything {
        let terminal = inTerminal ? state.terminal : nil
        let tab = ws?.tabs.first { $0.id == ws?.active }
        let host = tab?.hostId ?? state.setupHost
        let run: (String) -> Void = { action in
            if let terminal { _ = terminal.onAction(action) } else { state.inTerminal(action) }
        }
        if let host {
            for c in state.core.app.commands(host: host, pane: terminal?.id) {
                var about: [String] = []
                if let source = c.source { about.append(source) }
                if !blank(c.detail) { about.append(c.detail) }
                all.append(Entry(kind: "Command", name: c.title, detail: about.joined(separator: ", "), words: c.words, icon: c.source == nil ? .play : .puzzle) { run(c.action) })
            }
            for x in state.core.setups[host]?.snippets ?? [] where x.enabled && x.missing.isEmpty {
                all.append(Entry(kind: "Snippet", name: x.title, detail: x.line.map { $0.text }.joined(), words: x.tags + x.words, icon: .braces) { run(x.action) })
            }
        }
        for a in ACTIONS {
            let fits: Bool
            switch a.needs {
            case .nothing: fits = true
            case .terminal: fits = inTerminal
            case .tabs: fits = inTerminal && ((ws?.tabs.count ?? 0) > 1 || (ws?.hosts.count ?? 0) > 1)
            case .panes: fits = inTerminal && (tab?.panes.count ?? 0) > 1
            case .wide: fits = (terminal?.splits == true && tab?.zoomed == false && (tab?.panes.count ?? 0) > 1) || (inTerminal && state.pairs)
            }
            if !fits { continue }
            all.append(Entry(kind: "", name: a.label, words: [a.words, a.name.replacingOccurrences(of: "_", with: " ")], icon: a.icon) {
                if let terminal { _ = terminal.onAction(a.name) } else { _ = state.does(a.name) }
            })
        }
        all += settingEntries(state, setup: state.setupHost.flatMap { state.core.setups[$0] })
    }
    return all
}

@MainActor
struct FinderScreen: View {
    let state: AppState
    let finder: Finder
    /// From when it was opened, or the list would change under the finger.
    @State private var all: [Entry] = []

    init(state: AppState, finder: Finder) {
        self.state = state
        self.finder = finder
    }

    private var host: String? {
        state.core.workspace.flatMap { w in w.tabs.first { $0.id == w.active }?.hostId } ?? state.setupHost
    }

    /// When any of this changes, there's something new to find.
    private struct Known: Equatable {
        let finder: Finder
        let workspaces: Int
        /// The start screen is read when somebody looks, so this may come after the list was made.
        let running: Int
        let hosts: Int
        let snippets: Int?
        let plugins: Int?
    }

    private var known: Known {
        let setup = host.flatMap { state.core.setups[$0] }
        return Known(finder: finder, workspaces: state.core.start.workspaces.count, running: state.core.start.running.count,
                     hosts: state.core.hosts.count, snippets: setup?.snippets.count, plugins: setup?.plugins.count)
    }

    private var hint: String {
        switch finder {
        case .everything: "Search everything"
        case .workspaces: "Switch workspace"
        case .hosts: "New tab on a host"
        }
    }

    private func close() { state.finder = nil }

    var body: some View {
        FinderPage(all: all, hint: hint, onClose: { close() }, onPick: { e in
            close()
            e.go()
        })
        .watching(state.core, .start)
        .onAppear { state.core.reread(.workspaces) }
        // Its snippets and commands are found too, without a visit to its settings.
        .task(id: host) {
            guard let host, finder == .everything else { return }
            state.edit({ [core = state.core] in core.app.loadSetup(host: host) }, failed: { _ in })
        }
        .onChange(of: known, initial: true) {
            all = entries(state, what: finder, hosts: state.core.hosts, ws: state.core.workspace, start: state.core.start)
        }
    }
}

/// What fits `query`, the best first.
func find(_ query: String, all: [Entry]) -> [Entry] {
    let labels = all.map { (e: Entry) -> String in
        let said: [String] = [e.name, e.detail ?? ""] + e.words
        return said.filter { !blank($0) }.joined(separator: "\n")
    }
    return search(query: query.trimmingCharacters(in: .whitespacesAndNewlines), labels: labels).map { all[Int($0.index)] }
}

private func blank(_ s: String) -> Bool { s.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

/// The whole screen on a phone, a box over the rest where there's room.
@MainActor
struct FinderPage: View {
    let all: [Entry]
    let hint: String
    let onClose: () -> Void
    let start: String
    let onPick: (Entry) -> Void
    @Environment(\.window) private var window

    init(all: [Entry], hint: String, onClose: @escaping () -> Void = {}, start: String = "", onPick: @escaping (Entry) -> Void = { _ in }) {
        self.all = all
        self.hint = hint
        self.onClose = onClose
        self.start = start
        self.onPick = onPick
    }

    var body: some View {
        if window.wide {
            ZStack(alignment: .top) {
                goatty.scrim.c.ignoresSafeArea()
                    .onTapGesture(perform: onClose)
                    .accessibilityLabel("Close").accessibilityAddTraits(.isButton).accessibilityAction(.default, onClose)
                FinderList(all: all, hint: hint, onClose: onClose, start: start, onPick: onPick, boxed: true)
                    .background(goatty.dialog.c)
                    .clipShape(.round(Round.extraLarge))
                    .frame(maxWidth: 600, maxHeight: 560, alignment: .top)
                    .padding(.init(top: 48, leading: 16, bottom: 16, trailing: 16))
            }
            .accessibilityAction(.escape, onClose)
        } else {
            FinderList(all: all, hint: hint, onClose: onClose, start: start, onPick: onPick, boxed: false)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
                .background(goatty.bg.c.ignoresSafeArea())
                .accessibilityAction(.escape, onClose)
        }
    }
}

/// The field and what was found with it.
@MainActor
private struct FinderList: View {
    let all: [Entry]
    let hint: String
    let onClose: () -> Void
    let onPick: (Entry) -> Void
    /// As tall as what's in it, not as the screen.
    let boxed: Bool
    @State private var query: String
    @State private var chosen = 0
    @State private var tall: CGFloat = 560
    @FocusState private var focused: Bool

    init(all: [Entry], hint: String, onClose: @escaping () -> Void, start: String, onPick: @escaping (Entry) -> Void, boxed: Bool) {
        self.all = all
        self.hint = hint
        self.onClose = onClose
        self.onPick = onPick
        self.boxed = boxed
        _query = State(initialValue: start)
    }

    private struct Hit {
        let entry: Entry
        /// Which characters of its name fit.
        let marked: Set<Int>
    }

    private func hits() -> [Hit] {
        let labels = all.map { (e: Entry) -> String in
            let said: [String] = [e.name, e.detail ?? "", e.kind] + e.words
            return said.filter { !blank($0) }.joined(separator: "\n")
        }
        return search(query: query.trimmingCharacters(in: .whitespacesAndNewlines), labels: labels).map { f in
            Hit(entry: all[Int(f.index)], marked: Set(f.positions.map { Int($0) }))
        }
    }

    var body: some View {
        let found = hits()
        let picked = max(0, min(chosen, found.count - 1))
        VStack(spacing: 0) {
            HStack(spacing: 6) {
                IconAction(.arrowLeft, "Close", tint: goatty.text.c, action: onClose)
                TextField("", text: $query, prompt: Text(hint).foregroundStyle(goatty.faint.c))
                    .style(.bodyLarge)
                    .tint(goatty.accent.c)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .submitLabel(.go)
                    .focused($focused)
                    .accessibilityLabel(hint)
                    .onSubmit { if found.indices.contains(picked) { onPick(found[picked].entry) } }
                    .onKeyPress(.downArrow) {
                        chosen = max(0, min(picked + 1, found.count - 1))
                        return .handled
                    }
                    .onKeyPress(.upArrow) {
                        chosen = max(picked - 1, 0)
                        return .handled
                    }
                    .onKeyPress(.escape) {
                        onClose()
                        return .handled
                    }
                if !query.isEmpty { IconAction(.x, "Clear") { query = "" } }
            }
            .padding(.horizontal, 6)
            .frame(minHeight: 60)
            if found.isEmpty {
                Text("Nothing found").style(.bodyLarge, goatty.muted.c)
                    .padding(24)
                    .frame(maxWidth: .infinity, alignment: .leading)
            } else {
                ScrollViewReader { list in
                    ScrollView {
                        LazyVStack(spacing: 0) {
                            ForEach(found.indices, id: \.self) { i in
                                row(found[i], on: i == picked).id(i)
                            }
                        }
                        .padding(.horizontal, 8).padding(.vertical, 4)
                        .measure { tall = $0.height }
                    }
                    .frame(maxHeight: boxed ? max(tall, 60) : .infinity)
                    .onChange(of: query) { list.scrollTo(0, anchor: .top) }
                    .onChange(of: chosen) { list.scrollTo(chosen) }
                }
            }
        }
        .onChange(of: query) { chosen = 0 }
        .task {
            // The menu it was opened from may still have the keys.
            try? await Task.sleep(for: .milliseconds(60))
            focused = true
        }
    }

    private func row(_ hit: Hit, on: Bool) -> some View {
        let e = hit.entry
        return Button { onPick(e) } label: {
            HStack(spacing: 14) {
                sign(e).frame(width: 28, height: 28)
                VStack(alignment: .leading, spacing: 0) {
                    Text(marked(e.name, hit.marked)).style(.bodyLarge).lineLimit(1)
                    if let detail = e.detail, !detail.isEmpty {
                        Text(verbatim: detail).style(.bodySmall, goatty.muted.c).lineLimit(1)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                if !e.kind.isEmpty { Text(e.kind).style(.labelMedium, goatty.faint.c) }
            }
            .padding(.horizontal, 12).padding(.vertical, 8)
            .frame(minHeight: 52)
            .background(on ? goatty.surfaceHover.c : Color.clear, in: .round(Round.medium))
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .hoverEffect(.highlight)
        .accessibilityAddTraits(on ? .isSelected : [])
    }

    @ViewBuilder private func sign(_ e: Entry) -> some View {
        if let workspace = e.workspace {
            Monogram(uid: workspace, name: e.name, size: 28)
        } else if let program = e.program {
            ProgramMark(icon: program, size: 20)
        } else {
            Glyph(e.icon, tint: e.tint?.c ?? goatty.muted.c)
        }
    }

    /// The characters that fit, in the accent's color.
    private func marked(_ name: String, _ at: Set<Int>) -> AttributedString {
        if at.isEmpty { return AttributedString(name) }
        var out = AttributedString()
        // The core counts Unicode's characters, not what Swift calls one.
        for (n, scalar) in name.unicodeScalars.enumerated() {
            var part = AttributedString(String(scalar))
            if at.contains(n) {
                part.foregroundColor = goatty.accentText.c
                part.font = .custom("Inter-SemiBold", size: 16, relativeTo: .body)
            }
            out += part
        }
        return out
    }
}
