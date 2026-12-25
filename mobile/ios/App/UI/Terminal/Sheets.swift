import QuickLook
import SwiftUI

/// Everything that comes over the terminal. It takes no room itself: it shows
/// what `term.sheet` asks for.
struct Sheets: View {
    private let term: TerminalState
    private let ws: WorkspaceView
    private let tab: TabView_
    private let pane: PaneView?
    private let hosts: [HostView]
    private let panes: [PaneView]
    @Environment(\.window) private var window

    init(term: TerminalState, ws: WorkspaceView, tab: TabView_, pane: PaneView?, hosts: [HostView], panes: [PaneView]) {
        self.term = term
        self.ws = ws
        self.tab = tab
        self.pane = pane
        self.hosts = hosts
        self.panes = panes
    }

    private var app: AppState { term.app }

    /// What comes up from below, if that's what is asked for.
    private var below: Binding<Sheet?> {
        Binding(get: {
            switch term.sheet {
            case .menu?, .panes?, .pickTab?, .link?: return term.sheet
            default: return nil
            }
        }, set: { new in
            guard new == nil else { return }
            // Another one may be there by now.
            switch term.sheet {
            case .menu?, .panes?, .pickTab?, .link?: term.closeSheet()
            default: break
            }
        })
    }

    /// The questions of the terminal's own.
    private var asked: Binding<Sheet?> {
        Binding(get: {
            switch term.sheet {
            case .busy?, .paste?: return term.sheet
            default: return nil
            }
        }, set: { new in
            guard new == nil else { return }
            switch term.sheet {
            case .busy?, .paste?: term.closeSheet()
            default: break
            }
        })
    }

    private func does(_ name: String) {
        if !term.onAction(name) { app.say("Nothing to do here.") }
    }

    var body: some View {
        Color.clear.frame(width: 0, height: 0)
            .bottom(of: below) { sheet, leave in over(sheet, leave) }
            .ask(of: asked) { sheet in question(sheet) }
            .background {
                TabSheets(app: app, sheet: term.sheet, ws: ws, hosts: hosts, front: tab, show: { new in
                    if let new { term.sheet = new } else { term.closeSheet() }
                })
            }
    }

    @ViewBuilder private func over(_ sheet: Sheet, _ leave: @escaping (@escaping () -> Void) -> Void) -> some View {
        switch sheet {
        case .menu:
            TerminalMenu(
                pane: pane, host: hosts.first { $0.host.id == tab.hostId }, hosts: hosts, selection: term.status?.selection == true,
                textSize: app.core.settings.fontSize, touchProgram: term.touchProgram, several: tab.panes.count > 1, waiting: waits(app),
                onAction: { does($0) }, onTouch: { term.touchProgram = $0 }, leave: leave
            )
        case .panes:
            PanesSheet(
                tab: tab, canZoom: (term.splits && !tab.zoomed && tab.panes.count > 1) || (window.wide && tab.zoomed),
                onPane: { app.act(.focusPane(tab: tab.id, session: $0.session)) }, onAction: { does($0) }, leave: leave
            )
        case .pickTab(let merge): pick(merge, leave)
        case .link(let link): LinkSheet(term: term, link: link, leave: leave)
        default: EmptyView()
        }
    }

    private func pick(_ merge: Bool, _ leave: @escaping (@escaping () -> Void) -> Void) -> some View {
        // Panes stay on their host.
        let others = zip(ws.tabs, tabNames(ws.tabs)).filter { $0.0.id != tab.id && $0.0.hostId == tab.hostId }
        return PickTab(merge: merge, tabs: others.map { $0.0 }, names: others.map { $0.1 }, onPick: { picked in
            if !merge {
                app.act(.movePane(to: picked?.id))
            } else if let picked {
                app.act(.mergeTab(from: picked.id, into: tab.id))
            }
        }, leave: leave)
    }

    @ViewBuilder private func question(_ sheet: Sheet) -> some View {
        switch sheet {
        case .busy(let program, let line):
            BusyDialog(program: program, line: line, onCopy: {
                term.closeSheet()
                term.pick(nil)
            }, onDismiss: { term.closeSheet() })
        case .paste(let text, let warnings):
            PasteDialog(
                text: text, warnings: warnings, check: { term.pane?.pasteWarnings(text: $0) ?? [] },
                onPaste: {
                    term.closeSheet()
                    term.paste($0, confirmed: true)
                },
                onDismiss: { term.closeSheet() }
            )
        default: EmptyView()
        }
    }
}

/// What's done with a single tab, over the terminal and over all of them. It
/// takes no room itself: it shows what `sheet` asks for. `front`: the one
/// others can be brought into.
struct TabSheets: View {
    let app: AppState
    let sheet: Sheet?
    let ws: WorkspaceView
    let hosts: [HostView]
    let front: TabView_?
    let show: (Sheet?) -> Void

    private struct Closing {
        let name: String
        let close: [WorkspaceAction]
        let detach: [WorkspaceAction]
    }

    private func tab(_ id: UInt64) -> TabView_? { ws.tabs.first { $0.id == id } }

    private var menu: Binding<UInt64?> {
        Binding(get: {
            if case .tab(let id)? = sheet, tab(id) != nil { return id }
            return nil
        }, set: { new in
            if new == nil, case .tab? = sheet { show(nil) }
        })
    }

    private var renaming: Binding<UInt64?> {
        Binding(get: {
            if case .rename(let id)? = sheet { return id }
            return nil
        }, set: { new in
            if new == nil, case .rename? = sheet { show(nil) }
        })
    }

    private var confirming: Binding<Closing?> {
        Binding(get: {
            if case .close(let name, let close, let detach)? = sheet { return Closing(name: name, close: close, detach: detach) }
            return nil
        }, set: { new in
            if new == nil, case .close? = sheet { show(nil) }
        })
    }

    /// The tab whose menu is open is gone.
    private var gone: Bool {
        if case .tab(let id)? = sheet { return tab(id) == nil }
        return false
    }

    var body: some View {
        Color.clear.frame(width: 0, height: 0)
            .bottom(of: menu) { id, leave in
                if let t = tab(id) { TabSheet(app: app, t: t, ws: ws, hosts: hosts, front: front, show: show, leave: leave) }
            }
            .ask(of: renaming) { id in rename(id) }
            .ask(of: confirming) { closing in confirm(closing) }
            .onChange(of: gone, initial: true) { if gone { show(nil) } }
    }

    private func rename(_ id: UInt64) -> some View {
        let t = tab(id)
        return NameDialog(
            "Rename the tab", start: t?.name ?? "", placeholder: t?.front?.label ?? "", hint: "Empty: named after what runs in it",
            onDismiss: { show(nil) }
        ) { name in
            show(nil)
            app.act(.renameTab(tab: id, name: name.isEmpty ? nil : name))
        }
    }

    private func confirm(_ closing: Closing) -> some View {
        Ask(
            "Close \(closing.name)?", confirm: "Close", danger: true, dismiss: "Keep it running",
            onConfirm: {
                show(nil)
                app.actAll(closing.close)
            },
            onDismiss: { show(nil) },
            onOther: {
                show(nil)
                app.actAll(closing.detach)
            }
        ) {
            BodyText("Something still runs in it and would stop. If you keep it running, you find it under All tabs and on the start screen.")
        }
    }
}

/// The menu of one tab, with what its terminal says.
private struct TabSheet: View {
    let app: AppState
    let t: TabView_
    let ws: WorkspaceView
    let hosts: [HostView]
    let front: TabView_?
    let show: (Sheet?) -> Void
    let leave: (@escaping () -> Void) -> Void
    @State private var look = ""

    var body: some View {
        let at = ws.tabs.firstIndex { $0.id == t.id } ?? 0
        let names = tabNames(ws.tabs)
        TabMenu(
            tab: t, name: names.indices.contains(at) ? names[at] : t.label, host: hosts.first { $0.host.id == t.hostId }, hosts: hosts,
            at: at, count: ws.tabs.count, severalHosts: ws.hosts.count > 1, act: actions, look: look, leave: leave
        )
        .task(id: t.front?.pane) {
            guard let pane = t.front?.pane else {
                look = ""
                return
            }
            let rows = await offMain { [core = app.core] in core.app.pane(id: pane)?.screenText() ?? [] }
            look = lastLines(rows, count: LOOK)
        }
    }

    private var actions: TabActions {
        var merge: (() -> Void)?
        if let front, t.id != front.id, t.hostId == front.hostId {
            merge = { app.act(.mergeTab(from: t.id, into: front.id)) }
        }
        return TabActions(
            rename: { show(.rename(t.id)) },
            duplicate: { app.act(.duplicateTab(tab: t.id)) },
            move: { app.act(.moveTab(tab: t.id, by: Int32($0))) },
            merge: merge,
            detach: { app.act(.detachTab(tab: t.id)) },
            detachOthers: { app.act(.detachOthers(tab: t.id)) },
            detachHost: { app.asking = .detachHost(t.hostId) },
            close: { closing(app, t, show: show) },
            closeOthers: { closingOthers(app, t, ws, show: show) }
        )
    }
}

/// Ends what runs in it, after asking if something does.
@MainActor func closing(_ app: AppState, _ tab: TabView_, show: (Sheet?) -> Void) {
    closing(app, tab.panes, tab.label, [.closeTab(tab: tab.id)], [.detachTab(tab: tab.id)], show: show)
}

@MainActor func closingOthers(_ app: AppState, _ tab: TabView_, _ ws: WorkspaceView?, show: (Sheet?) -> Void) {
    let others = (ws?.tabs ?? []).filter { $0.id != tab.id }.flatMap { $0.panes }
    closing(app, others, "the other tabs", [.closeOthers(tab: tab.id)], [.detachOthers(tab: tab.id)], show: show)
}

@MainActor func closing(_ app: AppState, _ panes: [PaneSpot], _ name: String, _ close: [WorkspaceAction], _ detach: [WorkspaceAction], show: (Sheet?) -> Void) {
    let runs = panes.contains { $0.busy && !$0.ended }
    let setting = app.core.settings.closeBusy
    if !runs || setting == .close {
        app.actAll(close)
    } else if setting == .detach {
        app.actAll(detach)
    } else {
        show(.close(name: name, close: close, detach: detach))
    }
}

/// The last thing a terminal says, for a preview. An editor's empty lines say nothing.
func lastLines(_ rows: [String], count: Int) -> String {
    var all = rows.map { row -> String in
        var row = row
        while row.last?.isWhitespace == true { row.removeLast() }
        return row
    }
    while let last = all.last, !last.contains(where: { $0.isLetter || $0.isNumber }) { all.removeLast() }
    return all.suffix(count).joined(separator: "\n")
}

/// Text sizes are tried out with the menu open.
private let STAYS: Set<String> = ["increase_font_size", "decrease_font_size", "reset_font_size"]

/// What a thumb can't do otherwise. Jumping between commands is next to the way
/// down while scrolled up, changing the typed command is the composer's job,
/// and how typing works is a setting.
struct TerminalMenu: View {
    private let pane: PaneView?
    private let host: HostView?
    private let hosts: [HostView]
    private let selection: Bool
    private let textSize: Float
    private let touchProgram: Bool
    /// The tab has more than one pane.
    private let several: Bool
    /// Something in the settings needs the user.
    private let waiting: Bool
    private let onAction: (String) -> Void
    private let onTouch: (Bool) -> Void
    private let leave: (@escaping () -> Void) -> Void
    @Environment(\.window) private var window

    init(
        pane: PaneView?, host: HostView?, hosts: [HostView], selection: Bool, textSize: Float, touchProgram: Bool,
        several: Bool = false, waiting: Bool = false, onAction: @escaping (String) -> Void = { _ in },
        onTouch: @escaping (Bool) -> Void = { _ in }, leave: @escaping (@escaping () -> Void) -> Void
    ) {
        self.pane = pane
        self.host = host
        self.hosts = hosts
        self.selection = selection
        self.textSize = textSize
        self.touchProgram = touchProgram
        self.several = several
        self.waiting = waiting
        self.onAction = onAction
        self.onTouch = onTouch
        self.leave = leave
    }

    /// Close the sheet, then do it.
    private func does(_ name: String) {
        if STAYS.contains(name) {
            onAction(name)
        } else {
            leave { onAction(name) }
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            head
            VStack(spacing: 12) {
                quick
                if pane?.watching == true { fit }
                text
                RowGroup {
                    Item("Snippets", "Commands with blanks to fill in", icon: .braces) { does("snippets") }.trailing { Leads() }
                }
                if pane?.lineEditing == true { line }
                places
                ending
            }
            .padding(.horizontal, 12)
        }
    }

    private var head: some View {
        HStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 3) {
                Text(pane?.label ?? "Shell").style(.titleMedium, goatty.text.c).lineLimit(1)
                Place(host: host, hosts: hosts, folder: pane?.cwd)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            IconAction(.search, "Search everything") { does("command_palette") }
            IconAction(.sliders, waiting ? "Settings, something waits for you" : "Settings") { does("open_settings") }
                .overlay(alignment: .topTrailing) {
                    if waiting { Dot(goatty.warning.c, size: 8).offset(x: -8, y: 8).allowsHitTesting(false) }
                }
        }
        .padding(.leading, 20).padding(.trailing, 8).padding(.bottom, 12)
    }

    private var quick: some View {
        HStack(spacing: 8) {
            Big(icon: .clipboardPaste, label: "Paste") { does("paste") }
            if selection {
                Big(icon: .copy, label: "Copy") { does("copy") }
            } else {
                Big(icon: .copy, label: "Copy output") { does("copy_last_output") }
            }
            Big(icon: .search, label: "Find") { does("find") }
            Big(icon: .pencil, label: "Compose") { does("composer") }
        }
    }

    private var fit: some View {
        RowGroup {
            Item(window.wide ? "Fit to screen" : "Fit to phone", "Another device sets the size now", icon: .maximize2) { does("take_session_size") }
        }
    }

    /// The text size with one decimal, and none if that's a zero.
    private var shownSize: String {
        let tenths = Int(textSize * 10)
        return tenths % 10 == 0 ? "\(tenths / 10)" : "\(tenths / 10).\(tenths % 10)"
    }

    private var text: some View {
        RowGroup {
            Item("Text size", icon: .caseSensitive).controls {
                NumberStepper(shown: shownSize, less: "Smaller text", more: "Bigger text", onLess: { does("decrease_font_size") }, onMore: { does("increase_font_size") })
            }
            if pane?.usesMouse == true {
                SwitchItem("Touch controls the program", "Off: touch scrolls and selects", on: touchProgram, icon: .hand, onChange: onTouch)
            }
            Item("Read last output", "Full screen, with search", icon: .fileText) { does("view_last_output") }
        }
    }

    private var line: some View {
        HStack(spacing: 8) {
            QuietButton("Add sudo", .shield, wide: true) { does("toggle_sudo") }
            QuietButton("Clear screen", .eraser, wide: true) { does("clear_screen") }
        }
    }

    private var places: some View {
        RowGroup {
            Item("All tabs", icon: .list) { does("list_sessions") }.trailing { Leads() }
            Item("Panes", several ? nil : "Split this tab", icon: .columns2) { does("panes") }.trailing { Leads() }
        }
    }

    private var ending: some View {
        let red = goatty.dangerTone.front
        return RowGroup {
            Item(several ? "Detach the pane" : "Detach the tab", "Keeps running on the host", icon: .archive) { does("detach_pane") }
            Item(several ? "Close the pane" : "Close the tab", icon: .x, iconTint: red, titleColor: red) { does("close_pane") }
        }
    }
}

/// An icon over a word, as large as a thumb likes it.
struct Big: View {
    let icon: Icon
    let label: String
    let onClick: () -> Void

    var body: some View {
        Button(action: onClick) {
            VStack(spacing: 8) {
                Glyph(icon, size: 21, tint: goatty.text.c)
                Text(label).style(.labelMedium, goatty.text.c).lineLimit(1).minimumScaleFactor(0.8)
            }
            .padding(.horizontal, 4).padding(.vertical, 14).frame(maxWidth: .infinity)
            .plate(goatty.control.c).contentShape(.rect)
        }
        .buttonStyle(Pressed(radius: Round.medium)).hoverEffect(.highlight)
    }
}

/// What can be done with a link or a file named in the terminal.
struct LinkSheet: View {
    private let term: TerminalState
    private let link: FoundLink
    private let leave: (@escaping () -> Void) -> Void

    @State private var busy = false
    /// Fetched, and to be saved somewhere.
    @State private var saving: URL?
    @State private var moving = false
    /// Fetched, and being looked at.
    @State private var looking: URL?

    init(term: TerminalState, link: FoundLink, leave: @escaping (@escaping () -> Void) -> Void) {
        self.term = term
        self.link = link
        self.leave = leave
    }

    var body: some View {
        LinkContent(
            target: link.target, busy: busy,
            onOpen: { url in leave { term.open(url) } },
            onCopy: { said in
                copy(said)
                leave {}
            },
            onOpenFile: { fetch { file in preview(file) } },
            onShareFile: { fetch { file in leave { share(file: file) } } },
            onSaveFile: {
                fetch { file in
                    saving = file
                    moving = true
                }
            },
            onShell: { dir in
                leave {
                    if let pane = term.app.core.panes.first(where: { $0.id == term.id }) { term.app.open(.shell(host: pane.hostId, cwd: dir)) }
                }
            },
            onType: { path in leave { term.paste(quoted(path), confirmed: false) } }
        )
        .fileMover(isPresented: $moving, file: saving) { result in
            switch result {
            case .success:
                term.app.say("Saved")
                leave {}
            case .failure(let error):
                term.app.say(error.words)
            }
        }
        .quickLookPreview($looking)
    }

    /// Fetch the file, then do something with it.
    private func fetch(_ then: @escaping @MainActor (URL) -> Void) {
        guard case .remote(let path, _, _, _, _, _) = link.target, let pane = term.pane else { return }
        busy = true
        term.app.run({ try pane.download(path: path) }, done: { file in
            busy = false
            then(URL(fileURLWithPath: file))
        }, failed: { error in
            busy = false
            term.app.say(error.words)
        })
    }

    /// Shows it, if the phone knows how.
    private func preview(_ file: URL) {
        if QLPreviewController.canPreview(file as NSURL) {
            looking = file
            return
        }
        // A file with an ending nobody knows may still be text.
        if looksLikeText(file) {
            let text = file.appendingPathExtension("txt")
            try? FileManager.default.removeItem(at: text)
            if (try? FileManager.default.copyItem(at: file, to: text)) != nil {
                looking = text
                return
            }
        }
        term.app.say("No app opens this kind of file. Share or save it instead.")
    }
}

private func looksLikeText(_ file: URL) -> Bool {
    guard let handle = try? FileHandle(forReadingFrom: file) else { return false }
    defer { try? handle.close() }
    let head = (try? handle.read(upToCount: 4096)) ?? Data()
    return !head.contains(0)
}

/// A path as one word for a shell.
func quoted(_ path: String) -> String {
    let plain = path.unicodeScalars.allSatisfy { c in
        c.properties.isAlphabetic || c.properties.generalCategory == .decimalNumber || "/._-+:@%,".unicodeScalars.contains(c)
    }
    if plain { return path }
    return "'" + path.replacingOccurrences(of: "'", with: "'\\''") + "'"
}

struct LinkContent: View {
    let target: LinkTarget
    var busy = false
    var onOpen: (String) -> Void = { _ in }
    var onCopy: (String) -> Void = { _ in }
    var onOpenFile: () -> Void = {}
    var onShareFile: () -> Void = {}
    var onSaveFile: () -> Void = {}
    var onShell: (String) -> Void = { _ in }
    var onType: (String) -> Void = { _ in }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 8) { what }
                .padding(.horizontal, 16).frame(maxWidth: .infinity, alignment: .leading)
            if busy {
                HStack(spacing: 12) {
                    Spinner()
                    BodyText("Getting the file")
                }
                .padding(16)
            } else {
                RowGroup { ways }.padding(.horizontal, 12).padding(.top, 14)
            }
        }
    }

    private func title(_ said: String) -> some View { Text(said).style(.titleMedium, goatty.text.c) }

    @ViewBuilder private var what: some View {
        switch target {
        case .web(let url):
            // The part that says whose page it is, on its own.
            title(URL(string: url)?.host(percentEncoded: false) ?? "Link")
            CodeBlock(url)
        case .otherApp(let url):
            title("Opens another app")
            CodeBlock(url)
            BodyText("A program in the terminal wrote this link. Only open it if you expect it.", goatty.warningTone.front)
        case .remote(let path, let line, _, let isDir, let bytes, _):
            title(name(path))
            BodyText(path, goatty.muted.c)
            HStack(spacing: 6) {
                Pill(isDir ? "Folder" : size(bytes), icon: isDir ? .folderOpen : .fileText)
                if let line { Pill("Line \(line)") }
            }
        case .elsewhere(let host, let path):
            title("A file on \(host)")
            CodeBlock(path)
        }
    }

    private func name(_ path: String) -> String {
        var path = path
        while path.hasSuffix("/") { path.removeLast() }
        return path.split(separator: "/").last.map(String.init) ?? "/"
    }

    @ViewBuilder private var ways: some View {
        switch target {
        case .web(let url):
            Item("Open", icon: .externalLink) { onOpen(url) }
            Item("Copy the address", icon: .copy) { onCopy(url) }
        case .otherApp(let url):
            Item("Copy the address", icon: .copy) { onCopy(url) }
            Item("Open anyway", icon: .externalLink) { onOpen(url) }
        case .remote(let path, _, _, let isDir, _, let canDownload):
            if isDir {
                Item("New shell here", icon: .squareTerminal) { onShell(path) }
            } else if canDownload {
                Item("Open on this phone", icon: .externalLink, onClick: onOpenFile)
                Item("Save", icon: .download, onClick: onSaveFile)
                Item("Share", icon: .upload, onClick: onShareFile)
            }
            Item("Copy the path", icon: .copy) { onCopy(path) }
            Item("Type the path", icon: .textCursorInput) { onType(path) }
        case .elsewhere(_, let path):
            Item("Copy the path", icon: .copy) { onCopy(path) }
        }
    }
}

extension PasteWarning {
    func words() -> String {
        switch self {
        case .runsCommands(let commands): commands == 1 ? "A command runs as soon as you paste." : "\(commands) commands run as soon as you paste."
        case .multiline(let lines): "It has \(lines) lines."
        case .controlCharacters(let count): count == 1 ? "It has a control character, which acts like a key." : "It has \(count) control characters, which act like keys."
        case .hiddenCharacters(let count): count == 1 ? "It has a character you can't see." : "It has \(count) characters you can't see."
        case .downloadToShell: "It downloads something and runs it."
        case .large(let bytes): "It's large: \(bytes / 1024) KB."
        }
    }
}

/// Asks before something is pasted that does more than it seems, in an `.ask`.
struct PasteDialog: View {
    private let original: String
    private let warnings: [PasteWarning]
    private let check: ((String) -> [PasteWarning])?
    private let onPaste: (String) -> Void
    private let onDismiss: () -> Void
    @State private var text: String
    /// How high the preview's text is.
    @State private var height: CGFloat = 220

    init(
        text: String, warnings: [PasteWarning], check: ((String) -> [PasteWarning])? = nil,
        onPaste: @escaping (String) -> Void = { _ in }, onDismiss: @escaping () -> Void = {}
    ) {
        original = text
        self.warnings = warnings
        self.check = check
        self.onPaste = onPaste
        self.onDismiss = onDismiss
        _text = State(initialValue: text)
    }

    var body: some View {
        Ask("Paste this?", confirm: "Paste", onConfirm: { onPaste(text) }, onDismiss: onDismiss) {
            said
            preview
            join
        }
    }

    @ViewBuilder private var said: some View {
        let now = text == original ? warnings : check?(text) ?? warnings
        ForEach(now.indices, id: \.self) { i in
            HStack(spacing: 10) {
                Glyph(.triangleAlert, size: 16, tint: goatty.warning.c)
                BodyText(now[i].words())
            }
        }
    }

    private var preview: some View {
        ScrollView {
            Text(verbatim: visible(String(text.prefix(2000)))).style(.bodyMedium, goatty.text.c, mono: true)
                .padding(12).frame(maxWidth: .infinity, alignment: .leading)
                .measure { height = $0.height }
        }
        .frame(height: min(height, 220)).plate(goatty.inset.c, Round.small)
    }

    @ViewBuilder private var join: some View {
        let joined = joinLines(text: original)
        if joined != original {
            if text == original {
                QuietButton("Join the lines", .wrapText) { text = joined }
            } else {
                QuietButton("Separate lines again", .list) { text = original }
            }
        }
    }
}

/// A program runs where something was to be inserted, in an `.ask`.
struct BusyDialog: View {
    let program: String
    let line: String
    var onCopy: () -> Void = {}
    var onDismiss: () -> Void = {}

    var body: some View {
        Ask("\(program) is running", confirm: "Copy it", onConfirm: {
            copy(line)
            onCopy()
        }, onDismiss: onDismiss) {
            BodyText("It would get what you insert. Copy the command, or try again at the prompt.")
            CodeBlock(line)
        }
    }
}

/// Shows what would hide: escape as ␛, a zero-width space as ⟨U+200B⟩.
func visible(_ text: String) -> String {
    var out = ""
    for c in text.unicodeScalars {
        if c == "\n" || c == "\t" {
            out.unicodeScalars.append(c)
        } else if c.value < 0x20, let picture = Unicode.Scalar(0x2400 + c.value) {
            out.unicodeScalars.append(picture)
        } else if c.value == 0x7f {
            out += "␡" // ui-text: the sign for the delete character
        } else if c.properties.generalCategory == .format || c.properties.generalCategory == .control {
            out += "⟨" + String(format: "U+%04X", c.value) + "⟩" // ui-text: marks what can't be seen
        } else {
            out.unicodeScalars.append(c)
        }
    }
    return out
}
