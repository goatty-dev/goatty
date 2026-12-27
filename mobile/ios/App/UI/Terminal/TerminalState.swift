import Combine
import GameController
import SwiftUI

/// What lies over the terminal.
enum Sheet: Equatable {
    case menu
    /// The panes of the tab in front, and what can be done with them.
    case panes
    /// What can be done with one tab.
    case tab(UInt64)
    case rename(UInt64)
    /// Pick the tab to bring into this one, or the one the pane in front goes to.
    case pickTab(merge: Bool)
    case link(FoundLink)
    case paste(text: String, warnings: [PasteWarning])
    /// A command that can't be typed now: `program` would get it.
    case busy(program: String, line: String)
    /// Something still runs in what is about to be closed.
    case close(name: String, close: [WorkspaceAction], detach: [WorkspaceAction])
}

/// What's in the key bar's place to put a command together.
enum Picking {
    case snippets
    /// The blanks of one. `back`: it was picked from the list.
    case fill(Filling, back: Bool)

    var isSnippets: Bool { if case .snippets = self { true } else { false } }
}

/// One pane's place on screen: the view stays there while the panes in it change.
@MainActor @Observable
final class TermSlot: TerminalHost {
    @ObservationIgnored private unowned let term: TerminalState
    @ObservationIgnored weak var view: TerminalView?
    @ObservationIgnored private(set) var source: PaneSource?
    @ObservationIgnored private(set) var pane: UInt64 = 0
    @ObservationIgnored private(set) var host = ""
    @ObservationIgnored private(set) var session: UInt64 = 0
    @ObservationIgnored private var tab: UInt64 = 0
    private(set) var status: TerminalStatus?

    init(_ term: TerminalState) { self.term = term }

    func show(_ next: PaneSource?, _ number: UInt64, _ spot: PaneSpot, inTab: UInt64) {
        host = spot.hostId
        session = spot.session
        tab = inTab
        if source === next { return }
        pane = number
        source = next
        if status != nil { status = nil }
    }

    func onTouched() { term.touched(self, tab) }
    func onTap() { term.tapped() }
    func takesFocus() -> Bool { term.picking == nil }
    func onLink(_ at: CellPos) { term.link(at) }
    func onMenu() { term.sheet = .menu }
    func onAction(_ action: String) -> Bool { term.onAction(action) }
    func shortcut(_ key: KeyInput) -> String? { term.app.core.app.shortcut(key: key) }
    func onTextSize(_ size: Float, done: Bool) { term.textSize(size, done: done) }
    func onSwipe(_ dx: CGFloat) { term.swipe(dx) }
    func onSwiped(_ velocity: CGFloat?) { term.swiped(velocity) }
    func onStatus(_ status: TerminalStatus) { self.status = status }
    func onRefused() { term.refused(self) }
    func modifierHeld() -> Bool { term.modifierHeld() }
    func takeCtrl() -> Bool { term.takeCtrl() }
}

/// The terminals on screen, and everything their surroundings can do with them.
@MainActor @Observable
final class TerminalState {
    /// A real keyboard is connected. A simulator always says so.
    private static var keyboardThere: Bool {
        #if targetEnvironment(simulator)
        false
        #else
        GCKeyboard.coalesced != nil
        #endif
    }

    static let minSize: Float = 6
    static let maxSize: Float = 48
    static let defaultSize: Float = 12

    @ObservationIgnored let app: AppState

    /// Those on screen, by their place. The first one always is.
    @ObservationIgnored private(set) var surfaces: [TermSlot] = []

    /// The one in use.
    private(set) var focused: TermSlot! = nil

    var view: TerminalView? { focused.view }
    var pane: Pane? { focused.source?.pane }
    var id: UInt64 { focused.pane }
    var status: TerminalStatus? { focused.status }

    var sheet: Sheet?
    var composer = false
    private(set) var picking: Picking?

    /// The keyboard was open before something took the key bar's place.
    @ObservationIgnored private var wasTyping = false

    /// Taps and drags go to programs that use the mouse, not to the text.
    var touchProgram = true

    /// The text size while it changes; 0: not now.
    var sizing: Float = 0
    private(set) var keyboardShown = false

    /// There's a real keyboard.
    private(set) var hardware = TerminalState.keyboardThere

    /// Tabs of these hosts are folded away in the tab bar.
    var folded: Set<String> = []

    @ObservationIgnored private var subscriptions = Set<AnyCancellable>()

    init(_ app: AppState) {
        self.app = app
        surfaces = [TermSlot(self)]
        focused = surfaces[0]
        let center = NotificationCenter.default
        center.publisher(for: UIResponder.keyboardWillChangeFrameNotification).sink { [weak self] n in
            guard let self, let to = n.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect else { return }
            // What a real keyboard leaves of it is only a bar.
            let shown = UIScreen.main.bounds.intersection(to).height > 100
            if shown != keyboardShown { keyboardShown = shown }
        }.store(in: &subscriptions)
        center.publisher(for: UIResponder.keyboardDidHideNotification).sink { [weak self] _ in self?.putAway() }.store(in: &subscriptions)
        for name in [Notification.Name.GCKeyboardDidConnect, .GCKeyboardDidDisconnect] {
            center.publisher(for: name).receive(on: DispatchQueue.main).sink { [weak self] _ in self?.hardware = Self.keyboardThere }.store(in: &subscriptions)
        }
    }

    private var settings: Settings { app.core.settings }
    private var paneView: PaneView? { app.core.panes.first { $0.id == id } }
    private var workspace: WorkspaceView? { app.core.workspace }
    private var tab: TabView_? { workspace.flatMap { ws in ws.tabs.first { $0.id == ws.active } } }

    func surface(_ slot: Int) -> TermSlot {
        while surfaces.count <= slot { surfaces.append(TermSlot(self)) }
        return surfaces[slot]
    }

    /// Whether the pane is to be seen.
    func shows(_ pane: UInt64) -> Bool { surfaces.contains { $0.view != nil && $0.pane == pane } }

    /// What's typed goes to `session` of `host` from now on.
    func focus(_ host: String, _ session: UInt64) {
        guard let next = surfaces.first(where: { $0.host == host && $0.session == session && $0.view != nil }) else { return }
        if focused !== next { take(next) }
        if !composer, picking == nil { next.view?.requestFocus() }
    }

    /// The keyboard goes along to the next one, as it is.
    private func take(_ next: TermSlot) {
        let quiet = focused.view?.quiet ?? true
        focused = next
        if next.view?.isFirstResponder != true { next.view?.quiet = quiet }
    }

    /// The keyboard was put away with its own key: a real one still types here.
    private func putAway() {
        guard app.top == .terminal, sheet == nil, !composer, picking == nil, app.finder == nil, let view, !view.isFirstResponder, fieldInUse() == nil else { return }
        view.quiet = true
        view.requestFocus()
    }

    @ObservationIgnored private var shown: (String, UInt64)?

    /// Another terminal is in front: what was about the last one is over.
    func changed(_ host: String, _ session: UInt64) {
        if let s = shown, s == (host, session) { return }
        let first = shown == nil
        shown = (host, session)
        if first { return }
        sheet = nil
        composer = false
        picking = nil
        touchProgram = true
        app.core.app.clearModifiers()
        app.core.reread(.modifiers)
    }

    // ---- what the views report ----

    func touched(_ surface: TermSlot, _ tab: UInt64) {
        if app.resuming != nil { app.resuming = nil }
        if focused === surface { return }
        take(surface)
        surface.view?.requestFocus()
        app.act(.focusPane(tab: tab, session: surface.session))
    }

    func tapped() {
        // The list goes when something else is touched. Blanks half filled in stay.
        if let picking { return picking.isSnippets ? pick(nil) : () }
        if settings.inputMode == .composer { composer = true } else { view?.showKeyboard() }
    }

    func link(_ at: CellPos) {
        if settings.linkTap == .off { return tapped() }
        guard let pane else { return }
        app.run({ pane.linkAt(at: at) }, done: { [self] link in
            guard let link else { return tapped() }
            switch link.target {
            // Ours: only shows a page, so there's nothing to ask.
            case .otherApp(let url) where url.lowercased().hasPrefix(SCHEME): app.follow(url)
            case .web(let url) where settings.linkTap == .open: open(url)
            default: sheet = .link(link)
            }
        })
    }

    func textSize(_ size: Float, done: Bool) {
        let new = min(max(size, Self.minSize), Self.maxSize)
        sizing = new
        if done { keepSize(new) }
    }

    /// Saved, and the size's sign goes away after a moment.
    private func keepSize(_ new: Float) {
        app.run { [core = app.core] in core.change { $0.fontSize = new } }
        Task {
            try? await Task.sleep(for: .seconds(0.9))
            if sizing == new { sizing = 0 }
        }
    }

    // ---- from tab to tab ----

    @ObservationIgnored let pager = Pager()

    /// Tabs' panes are next to each other, where the window has room for that.
    @ObservationIgnored var splits = false

    /// The pane that was in use before a floating one, of each tab.
    @ObservationIgnored private var tiled: [UInt64: UInt64] = [:]

    /// The pane behind a floating one, or the one in front.
    func under(_ tab: TabView_) -> PaneSpot? {
        guard let front = tab.front else { return nil }
        if !front.floating {
            tiled[tab.id] = front.session
            return front
        }
        let all = tab.panes.filter { !$0.floating }
        return all.first { $0.session == tiled[tab.id] } ?? all.first ?? front
    }

    func page(_ tab: TabView_) -> StagePage { StagePage(tab: tab.id, pane: splits && !tab.zoomed ? nil : under(tab)?.session) }

    /// Its place in the row of all tabs and their panes.
    func order(_ page: StagePage) -> Int? {
        guard let i = workspace?.tabs.firstIndex(where: { $0.id == page.tab }), let tab = workspace?.tabs[i],
              let pane = tab.panes.firstIndex(where: { page.pane == nil || $0.session == page.pane }) else { return nil }
        return i * 1000 + pane
    }

    /// The pane next to this one, and after the last one the next tab.
    private func next(_ page: StagePage, _ direction: Int) -> StagePage? {
        guard let tabs = workspace?.tabs, let at = tabs.firstIndex(where: { $0.id == page.tab }) else { return nil }
        if settings.swipePanes, page.pane != nil {
            let panes = tabs[at].panes.filter { !$0.floating }
            let i = (panes.firstIndex { $0.session == page.pane } ?? -1) + direction
            if panes.indices.contains(i) { return StagePage(tab: page.tab, pane: panes[i].session) }
        }
        let i = at + direction
        return settings.swipeSessions && tabs.indices.contains(i) ? self.page(tabs[i]) : nil
    }

    func swipe(_ dx: CGFloat) { pager.drag(dx, next) }

    func swiped(_ velocity: CGFloat?) {
        let before = pager.front
        guard let page = pager.release(velocity) else { return }
        if let pane = page.pane, page.tab == before?.tab { app.act(.focusPane(tab: page.tab, session: pane)) } else { app.act(.selectTab(tab: page.tab)) }
    }

    @ObservationIgnored private var toldAt = -Double.infinity

    /// Every key says no; the reason comes once in a while.
    func refused(_ surface: TermSlot) {
        surface.view?.shake()
        let now = CACurrentMediaTime()
        if now - toldAt < 6 { return }
        toldAt = now
        app.say("Not connected. What you type now would be lost.")
    }

    func modifierHeld() -> Bool {
        let m = app.core.app.modifiers()
        return [m.ctrl, m.alt, m.shift, m.logo].contains { $0 != .off }
    }

    func takeCtrl() -> Bool {
        if app.core.app.modifiers().ctrl == .off { return false }
        app.core.app.clearModifiers()
        app.core.reread(.modifiers)
        return true
    }

    // ---- snippets and commands ----

    private var host: String { focused.host }
    private var session: UInt64 { focused.session }

    func pick(_ what: Picking?) {
        if picking == nil, what != nil { wasTyping = keyboardShown }
        picking = what
        if what != nil || composer { return }
        // Back to where one was typing, with the keyboard if it was there.
        if wasTyping { view?.showKeyboard() } else {
            view?.hideKeyboard()
            view?.requestFocus()
        }
    }

    private func snippets() {
        let (core, host) = (app.core, host)
        app.edit { core.app.loadSetup(host: host) }
        pick(.snippets)
    }

    /// Fill it in, or use it right away if there's nothing to.
    func use(_ from: @escaping @Sendable () throws -> Filling) {
        app.run(from, done: { [self] f in
            if f.fields(answers: [:]).isEmpty { place(f, [:], run: !f.isSnippet()) } else { pick(.fill(f, back: picking?.isSnippets == true)) }
        })
    }

    func useSnippet(_ plugin: String, _ id: String) {
        let (core, host) = (app.core, host)
        use { try core.app.fillSnippet(host: host, plugin: plugin, id: id) }
    }

    /// To the prompt, or into the text that's being written.
    func place(_ f: Filling, _ answers: [String: String], run: Bool) {
        if composer, f.isSnippet(), !run {
            let drafts = Drafts()
            let computer = app.core.hosts.computerOf(host)
            let before = drafts.load(computer, session)
            let blank = { (s: String) in s.allSatisfy(\.isWhitespace) }
            drafts.save(computer, session, [before, f.line(answers: answers)].filter { !blank($0) }.joined(separator: before.hasSuffix("\n") ? "" : " "))
            return pick(nil)
        }
        let number = id
        app.run({ try f.place(pane: number, answers: answers, run: run) }, done: { [self] placed in
            switch placed {
            case .done:
                pick(nil)
                view?.wrote()
                app.core.reread(.workspaces)
            case .busy(let program, let line): sheet = .busy(program: program, line: line)
            case .confirm(let line, let warnings):
                pick(nil)
                sheet = .paste(text: line, warnings: warnings)
            }
        })
    }

    /// What's typed at the prompt becomes a new snippet.
    func saveTyped() {
        Task {
            guard let line = await askCommandLine() else { return app.say("This needs goatty's shell at its prompt.") }
            if line.allSatisfy(\.isWhitespace) { return app.say("There's no typed command to save.") }
            app.setupHost = host
            app.go(.editSnippet(plugin: "", id: "", line: line))
        }
    }

    /// Put something on the key bar, among the keys behind More.
    func pin(_ label: String, _ action: String) {
        app.run({ [core = app.core] in
            var layout = core.app.keyLayout()
            let key = BarKey(label: label, action: .app(action: action), variants: [])
            if layout.more.isEmpty { layout.more = [KeyRow(keys: [])] }
            if !(layout.rows + layout.more).contains(where: { $0.keys.contains { $0.action == key.action } }) {
                layout.more[0].keys.append(key)
                try core.app.setKeyLayout(layout: layout)
            }
            core.reread(.settings)
        }, done: { [app] in app.say("On the key bar, under More") })
    }

    // ---- actions ----

    /// One of the app's or goatty's actions, by name. False: there's nothing to do.
    func onAction(_ action: String) -> Bool {
        if onWorkspace(action) || app.does(action) { return true }
        guard let pane else { return false }
        if action != "snippets", picking?.isSnippets == true { pick(nil) }
        switch action {
        case "paste": paste()
        case "copy": copySelection(clear: settings.clearAfterCopy)
        case "auto_copy": copySelection(clear: false)
        case "copy_or_interrupt":
            if pane.selection() == nil { return false }
            copySelection(clear: true)
        case "select_all": view?.selectAll(nil)
        case "find": output(last: false, find: "")
        case "find_selection": output(last: false, find: pane.selectionText()?.split(separator: "\n").first.map { $0.trimmingCharacters(in: .whitespaces) } ?? "")
        case "share_selection": if let text = pane.selectionText() { share(text) }
        case "view_last_output": output(last: true, find: nil)
        case "copy_last_output": copyLastOutput()
        case "previous_prompt": jump(previous: true)
        case "next_prompt": jump(previous: false)
        case "scroll_to_bottom": view?.scrollToBottom()
        case "scroll_page_up": page(1)
        case "scroll_page_down": page(-1)
        case "clear_command_line": edit(.clear)
        case "clear_screen": edit(.clearScreen)
        case "clear_all": edit(.clearAll)
        case "toggle_sudo": edit(.toggleSudo)
        case "edit_command_line": edit(.openEditor)
        case "copy_command_line":
            Task {
                guard let line = await askCommandLine() else { return }
                copy(line)
                app.say("Copied")
            }
        case "increase_font_size": resizeText(1)
        case "decrease_font_size": resizeText(-1)
        case "reset_font_size":
            sizing = Self.defaultSize
            keepSize(Self.defaultSize)
        case "toggle_keyboard": if keyboardShown { view?.hideKeyboard() } else { view?.showKeyboard() }
        case "composer":
            composer.toggle()
            if !composer { view?.requestFocus() }
        case "snippets": if picking == nil { snippets() } else { pick(nil) }
        case "save_command_line": saveTyped()
        case "context_menu": sheet = .menu
        case "take_session_size":
            pane.claimSize()
            view?.wrote()
        default: return command(action)
        }
        return true
    }

    /// One of the user's commands, a plugin's or a snippet, by its name.
    private func command(_ action: String) -> Bool {
        let (core, host) = (app.core, host)
        if action.hasPrefix("snippet.") {
            let parts = action.dropFirst("snippet.".count).split(separator: ".", maxSplits: 1).map(String.init)
            if parts.count == 2 { useSnippet(parts[0], parts[1]) }
        } else if action.hasPrefix("custom.") || action.hasPrefix("plugin.") {
            use { try core.app.fillCommand(host: host, action: action) }
        } else { return false }
        return true
    }

    /// What changes the workspace or how it's shown.
    private func onWorkspace(_ action: String) -> Bool {
        guard let tab, let workspace else { return false }
        let several = workspace.tabs.count > 1
        switch action {
        case "list_sessions": app.go(.workspace)
        case "panes": sheet = .panes
        case "rename_tab": sheet = .rename(tab.id)
        case "merge_tab": if several { sheet = .pickTab(merge: true) } else { app.say("There's no other tab.") }
        case "move_pane_to_tab": if several { sheet = .pickTab(merge: false) } else { app.act(.movePane(to: nil)) }
        case "close_tab": close(tab)
        case "close_pane": closePane()
        case "close_other_tabs": closeOthers(tab)
        case "detach_host": app.asking = .detachHost(tab.hostId)
        case "show_only_this_host": folded = Set(workspace.hosts.map(\.hostId)).subtracting([tab.hostId])
        case "show_all_hosts": folded = []
        case "toggle_vertical_tabs": app.run { [core = app.core] in core.change { $0.tabLook = $0.tabLook == .sidebar ? .modern : .sidebar } }
        case "toggle_tab_sidebar": app.run { [core = app.core] in core.change { $0.sidebarCollapsed.toggle() } }
        case "reattach_detached": if workspace.detached.isEmpty { app.say("Nothing is detached here.") } else { app.act(.reattach(tab: nil)) }
        default:
            // A key that would move between panes is the program's when there's only one.
            if action.hasPrefix("focus_pane_"), tab.panes.count < 2 { return false }
            guard let known = workspaceAction(name: action) else { return false }
            app.act(known)
        }
        return true
    }

    /// Ends what runs in it, after asking if something does.
    func close(_ tab: TabView_) { closing(app, tab) { self.sheet = $0 } }

    /// `pane`, or the one in use.
    func closePane(_ pane: PaneSpot? = nil) {
        guard let tab, let pane = pane ?? tab.front else { return }
        let focus = WorkspaceAction.focusPane(tab: tab.id, session: pane.session)
        closing(app, [pane], pane.label, [focus, .closePane], [focus, .detachPane]) { self.sheet = $0 }
    }

    func closeOthers(_ tab: TabView_) { closingOthers(app, tab, workspace) { self.sheet = $0 } }

    private func output(last: Bool, find: String?) { app.go(.output(pane: id, last: last, find: find)) }

    private func page(_ direction: Int) {
        guard let rows = status?.rows else { return }
        _ = pane?.scrollHistory(lines: Int32(direction * max(1, rows - 1)))
    }

    private func resizeText(_ by: Float) {
        let new = min(max((sizing > 0 ? sizing : settings.fontSize) + by, Self.minSize), Self.maxSize)
        sizing = new
        keepSize(new)
    }

    private func edit(_ action: LineAction) {
        if pane?.lineEdit(action: action) == true { view?.wrote() } else { app.say("This needs goatty's shell at its prompt.") }
    }

    func jump(previous: Bool) {
        Task {
            for _ in 0..<12 {
                switch pane?.jumpPrompt(previous: previous) {
                case .fetching: try? await Task.sleep(for: .seconds(0.2))
                case .noPrompts: return app.say("No commands to jump to. This needs goatty's shell.")
                case .end:
                    if !previous { view?.scrollToBottom() }
                    return
                default: return
                }
            }
        }
    }

    /// The line being typed, if goatty's shell is at its prompt.
    func askCommandLine() async -> String? {
        guard let pane, paneView?.lineEditing == true else { return nil }
        let id = id
        return await withCheckedContinuation { c in
            var listening: AnyCancellable?
            var over = false
            let answer = { (text: String?) in
                if over { return }
                over = true
                listening?.cancel()
                c.resume(returning: text)
            }
            // Listen first, then ask.
            listening = app.commandLine.sink { from, text in if from == id { answer(text) } }
            if !pane.lineEdit(action: .report) { return answer("") }
            DispatchQueue.main.asyncAfter(deadline: .now() + 2) { answer(nil) }
        }
    }

    /// A key on the key bar.
    func press(_ action: KeyAction, repeated: Bool) {
        if app.resuming != nil { app.resuming = nil }
        if case .app(let name) = action {
            if !onAction(name) { app.say("Nothing to do here.") }
            return
        }
        if status?.connected == false { return refused(focused) }
        _ = pane?.bar(action: action, repeat: repeated)
        view?.wrote()
        app.core.reread(.modifiers)
    }

    // ---- the clipboard ----

    private func copySelection(clear: Bool) {
        guard let text = pane?.selectionText() else { return }
        copy(text)
        if clear { pane?.clearSelection() }
        app.say("Copied")
    }

    /// What the last command wrote, without the command.
    private func copyLastOutput() {
        let number = id
        app.run({ [core = app.core] () -> String? in
            guard let out = core.app.pane(id: number)?.output(), let last = out.lastCommand() else { return nil }
            let all = out.commands()
            guard Int(last) < all.count else { return nil }
            var text = out.text(start: all[Int(last)].outputStart, end: all[Int(last)].outputEnd)
            while text.last?.isWhitespace == true { text.removeLast() }
            return text
        }, done: { [app] text in
            guard let text, !text.isEmpty else { return app.say("There's no output to copy.") }
            copy(text)
            let lines = text.split(separator: "\n", omittingEmptySubsequences: false).count
            app.say(lines == 1 ? "Copied 1 line" : "Copied \(lines) lines")
        })
    }

    func paste() {
        guard UIPasteboard.general.hasStrings, let text = UIPasteboard.general.string, !text.isEmpty else { return app.say("There's no text to paste.") }
        paste(text, confirmed: false)
    }

    func paste(_ text: String, confirmed: Bool) {
        switch pane?.paste(text: text, confirmed: confirmed) {
        case .confirm(let warnings): sheet = .paste(text: text, warnings: warnings)
        case .sent: view?.wrote()
        default: break
        }
    }

    // ---- links ----

    func open(_ url: String) { openWeb(url) { [app] in app.say("No app opens this.") } }

    /// Sheets and dialogs take the focus: hardware keys go to the terminal again.
    func closeSheet() {
        sheet = nil
        view?.requestFocus()
    }
}
