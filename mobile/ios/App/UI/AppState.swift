import Combine
import SwiftUI

/// Where in the app the user is.
enum Screen: Hashable {
    case home
    case hosts
    case editHost(String?)
    /// The ways to add one.
    case addHost
    case scan
    /// With six digits, with the host at this address if that's known.
    case pair(String = "")
    /// With a computer in the same network.
    case pairNearby(Nearby)
    /// How a host looks and what may be done there. `fresh`: it was paired just now.
    case nextSteps(String, fresh: Bool)
    /// Several hosts were paired with one code.
    case paired([String], problems: [String])
    /// Let another device into several hosts.
    case shareHosts
    case `import`
    case hostTailscale(String)
    case knownHosts
    case host(String)
    /// The open workspace with all its tabs.
    case workspace
    /// The open workspace, or the way there.
    case terminal
    case output(pane: UInt64, last: Bool, find: String?)
    case notices
    case keys
    case key(String)
    case settings
    case settingsOf(SettingsPage)
    case themes
    case fonts
    /// Change a theme, or make one from it.
    case editTheme(String)
    case shortcuts
    case shortcut(String)
    case backup
    case sync
    /// What a host shares, and what it has of its own. By the computer's id.
    case syncHost(String)
    case trustDevice(String)

    // Of a host's shells: which one is `AppState.setupHost`.
    case agentHooks
    case shellOf(ShellPage)
    case prompt
    case promptParts
    case folders
    case health
    case versions
    case plugins
    case plugin(String)
    /// What installing or updating it would do.
    case installPlugin(String)
    case snippets
    /// `id` empty: a new one, with `line` in it.
    case editSnippet(plugin: String, id: String, line: String = "")
    case aliases
    case editAlias(suffix: Bool, name: String?)
    case foundAliases
    case expansions
    case editExpansion(plugin: String, id: String)
    case commands
    case editCommand(String?)
    case keyBar
    case about
}

/// The places in the navigation bar.
let PLACES: [Screen] = [.home, .hosts, .settings]

extension Error {
    /// What went wrong, in the words of whoever knows.
    var words: String {
        let e: Error = self
        return switch e {
        case CoreError.NotConnected: "This host isn't connected."
        case CoreError.TailscaleOff(let near): ["Tailscale is off on this phone.", near].compactMap { $0 }.joined(separator: " ")
        case CoreError.NotReached(let why): why
        case CoreError.Failed(let why): why
        case KeyError.Failed(let why): why
        case KeyError.Duplicate(let name): "You already have this key. It's called \(name)."
        case KeyError.NeedsPassphrase: "Enter the key's passphrase."
        case PlatformError.Failed(let why): why
        default: localizedDescription
        }
    }

    /// The user closed a prompt: nothing to report.
    var isCancel: Bool {
        let e: Error = self
        return switch e {
        case CoreError.Cancelled, KeyError.Cancelled, PlatformError.Cancelled: true
        default: false
        }
    }
}

/// A question about workspaces, over whatever is on screen.
enum Asking: Equatable {
    case newWorkspace(host: String?)
    case rename(uid: String, name: String)
    case close(uid: String, name: String)
    /// Leave the host out of the open workspace.
    case detachHost(String)
}

/// What the search looks through.
enum Finder { case everything, workspaces, hosts }

/// goatty's own plugins on a host are being completed.
struct Fitting: Equatable {
    let host: String
    let names: [String]
    /// The one it's at.
    let at: Int
}

@MainActor @Observable
final class AppState {
    @ObservationIgnored nonisolated let core: Core
    private(set) var stack: [Screen] = [.home]

    /// What's said at the bottom for a moment.
    private(set) var message: String?
    let lock: Lock

    /// The command line of a pane, after it was asked for.
    @ObservationIgnored let commandLine = PassthroughSubject<(UInt64, String), Never>()

    /// The terminal on screen.
    @ObservationIgnored var terminal: TerminalState?

    /// Hosts the user disconnected: nobody contacts them again but the user.
    @ObservationIgnored var left = Set<String>()

    var asking: Asking?
    var finder: Finder?

    /// A code to pair with, until it's answered.
    var code: PairCode?

    /// A new host whose form is about to open, filled in from a code.
    var draft: Host? {
        // The form may be open already.
        didSet { if draft != nil { drafts += 1 } }
    }

    /// Counts what came for the form.
    private(set) var drafts = 0

    /// Notices over the app now, newest first.
    private(set) var toasts: [Notice] = []

    var top: Screen { stack.last! }

    /// At one of `PLACES`, with the navigation bar below it.
    var atPlace: Bool { stack.count == 1 }

    @ObservationIgnored private var subscriptions = Set<AnyCancellable>()

    init(_ core: Core) {
        self.core = core
        lock = Lock(core.settings.appLock)
        core.told.sink { [weak self] n in if n.inApp { self?.toast(n) } }.store(in: &subscriptions)
        core.over.sink { [weak self] key in self?.toasts.removeAll { $0.key == key } }.store(in: &subscriptions)
        core.events.sink { [weak self] pane, event in self?.happened(pane, event) }.store(in: &subscriptions)
    }

    // ---- moving around ----

    /// List and page are next to each other.
    var pairs = false

    /// The list that the page on top belongs to, by its place in the stack.
    var listAt: Int? { listOf(stack.count - 1) }

    /// The list that the screen at `i` belongs to, or is. What lies over that screen changes nothing.
    func listOf(_ i: Int) -> Int? {
        // A page on its way out may still ask.
        guard stack.indices.contains(i), let at = stack[...i].lastIndex(where: { $0 == .hosts || $0 == .settings }), !stack[(at + 1)..<(i + 1)].contains(where: \.whole) else { return nil }
        return at
    }

    @ObservationIgnored let aim = Aim()

    func go(_ screen: Screen) {
        wanted = false
        move(screen)
    }

    /// To `screen`, and there to the setting called `title`.
    func aimAt(_ title: String, _ screen: Screen) {
        aim.at = title
        go(screen)
    }

    /// Every move goes through here: the screens glide, and the keyboard goes.
    private func moving(_ change: () -> Void) {
        hideKeyboard()
        withAnimation(UIAccessibility.isReduceMotionEnabled ? .easeOut(duration: 0.15) : .smooth(duration: 0.34), change)
    }

    private func move(_ screen: Screen) {
        if top == screen { return }
        if screen == .terminal, let at = stack.firstIndex(of: .terminal) {
            // There's one terminal: what lies over it was left for it.
            return moving { stack.removeLast(stack.count - 1 - at) }
        }
        moving {
            // Next to its list, one page takes the place of another.
            if pairs, screen.listed, let at = listAt { stack.removeLast(stack.count - 1 - at) }
            stack.append(screen)
        }
    }

    /// To `screen`, and from there back to where the steps before it began.
    func replace(_ screen: Screen) {
        moving { while stack.count > 1, top.isStep { stack.removeLast() } }
        go(screen)
    }

    /// Hosts have been added or changed: out of the form, and to `host` if it's of interest now.
    func toHosts(_ host: String? = nil) {
        let changed = if case .editHost(.some) = top { true } else { false }
        moving { while stack.count > 1, top.isStep || top.isHostForm { stack.removeLast() } }
        if let host { go(.host(host)) } else if !changed, !stack.contains(.hosts) { goTo(.hosts) }
    }

    /// To one of `PLACES`, leaving everything else. Terminals stay open.
    func goTo(_ place: Screen) {
        wanted = false
        if stack == [place] { return }
        moving { stack = [place] }
    }

    /// The first place is where the way back ends.
    var canGoBack: Bool { !atPlace || top != .home }

    @discardableResult
    func back() -> Bool {
        guard canGoBack else { return false }
        aim.at = nil
        if top == .terminal {
            // Only the way there is given up: what's open stays open.
            if wanted || core.workspace == nil { core.app.stopOpening() }
            resuming = nil
        }
        wanted = false
        moving {
            // The page next to a list is no step of its own.
            if pairs, let at = listAt, stack.count == at + 2 { stack.removeLast() }
            if stack.count == 1 { stack = [.home] } else { stack.removeLast() }
        }
        return true
    }

    /// From the terminal up to all the tabs, and from there back to where one came from.
    func toWorkspace() {
        guard top == .terminal else { return go(.workspace) }
        if wanted { core.app.stopOpening() }
        resuming = nil
        wanted = false
        moving {
            stack.removeLast()
            if stack.last != .workspace { stack.append(.workspace) }
        }
    }

    @ObservationIgnored private var silence: Task<Void, Never>?

    func say(_ text: String) {
        withAnimation(.easeOut(duration: 0.2)) { message = text }
        UIAccessibility.post(notification: .announcement, argument: text)
        silence?.cancel()
        silence = Task {
            try? await Task.sleep(for: .seconds(min(10, 4 + Double(text.count) / 25)))
            if !Task.isCancelled { hush() }
        }
    }

    func hush() { withAnimation(.easeIn(duration: 0.2)) { message = nil } }

    /// Something that waits for the network or the disk. `work` runs in the
    /// background, `done` and `failed` on the main thread again.
    func run<T>(_ work: @escaping @Sendable () throws -> T, done: @escaping @MainActor (T) -> Void = { _ in }, failed: (@MainActor (Error) -> Void)? = nil) {
        Self.working.async {
            let result = Result(catching: work)
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    switch result {
                    case .success(let value): done(value)
                    case .failure(let e): if let failed { failed(e) } else if !e.isCancel { self.say(e.words) }
                    }
                }
            }
        }
    }

    private nonisolated static let working = DispatchQueue(label: "goatty.work", qos: .userInitiated, attributes: .concurrent)

    // ---- how the shells are set up ----

    /// The host the settings are about, once one was picked.
    private var pickedHost: String?

    /// That one, or the one the user is on, or was on last.
    var setupHost: String? {
        get {
            if let p = pickedHost, core.hosts.contains(where: { $0.host.id == p }) { return p }
            if let ws = core.workspace, let tab = ws.tabs.first(where: { $0.id == ws.active }) { return tab.hostId }
            let hosts = core.hosts
            return hosts.computers().max { a, b in
                let (x, y) = (a.phase == .connected, b.phase == .connected)
                return x != y ? y : hosts.lastUsed(a) < hosts.lastUsed(b)
            }?.host.id
        }
        set { pickedHost = newValue }
    }

    /// One change after the other: each starts from what the last one left.
    private nonisolated static let editing = DispatchQueue(label: "goatty.edit", qos: .userInitiated)

    /// Change how a host is set up. The core saves it a moment later.
    func edit(_ work: @escaping @Sendable () throws -> Void, done: @escaping @MainActor () -> Void = {}, failed: (@MainActor (Error) -> Void)? = nil) {
        Self.editing.async { [core] in
            let result = Result {
                try work()
                core.reread(.setup)
            }
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    switch result {
                    case .success: done()
                    case .failure(let e): if let failed { failed(e) } else { self.say(e.words) }
                    }
                }
            }
        }
    }

    /// How much is under way with the settings that hosts share.
    var syncing = 0

    /// goatty's own plugins on a host are being completed.
    private(set) var fitting: Fitting?

    /// Why that didn't work, by host.
    private(set) var unfit: [String: String] = [:]

    /// Put what `plugins` use on the host, one after the other, and give it to the shells that run there.
    func installTools(_ host: String, _ plugins: [PluginCard]) {
        guard fitting == nil, !plugins.isEmpty else { return }
        let names = plugins.map(\.name)
        fitting = Fitting(host: host, names: names, at: 0)
        unfit[host] = nil
        fit(host, plugins.map(\.id), names, 0, [])
    }

    private func fit(_ host: String, _ ids: [String], _ names: [String], _ at: Int, _ why: [String]) {
        let core = core
        guard at < ids.count else {
            fitting = nil
            if !why.isEmpty { unfit[host] = NSOrderedSet(array: why).array.map { "\($0)" }.joined(separator: "\n") }
            if why.count < ids.count { run({ _ = try core.app.reloadShells(host: host) }, done: { self.say("Your shells use it now") }) }
            return
        }
        fitting = Fitting(host: host, names: names, at: at)
        run({
            try core.app.installTool(host: host, plugin: ids[at])
            core.reread(.setup)
        }, done: { self.fit(host, ids, names, at + 1, why) }, failed: { self.fit(host, ids, names, at + 1, why + [$0.words]) })
    }

    /// Give running shells the new settings too.
    func reloadShells(_ hosts: String...) { reloadShells(hosts) }

    /// One message for all of them.
    func reloadShells(_ hosts: [String]) {
        let work: @Sendable () throws -> Int = { [core] in
            var n = 0
            for h in hosts { n += Int(try core.app.reloadShells(host: h)) }
            return n
        }
        run(work, done: { n in self.say(n == 0 ? "No shells to reload" : "Reloaded " + count(n, what: "shell", none: "")) })
    }

    // ---- workspaces ----

    /// The user asked to go somewhere and hasn't moved since: the app may take them there.
    private(set) var wanted = false

    /// What the app opened by itself, until it's there.
    var resuming: Resume?

    func open(_ target: Target) {
        run({ [core] in
            try core.app.open(target: target)
            core.reread(.workspaces)
        }, done: {
            self.wanted = true
            self.move(.terminal)
        })
    }

    /// What the terminal does as soon as there is one.
    var due: String?

    /// Do `action` in the terminal: the one that's open, or a new shell.
    func inTerminal(_ action: String) {
        due = action
        if core.workspace != nil { go(.terminal) } else if let host = setupHost { open(.shell(host: host, cwd: nil)) }
    }

    /// All the tabs of a workspace. Its hosts connect meanwhile: one of the tabs is next.
    func look(_ uid: String) {
        run({ [core] in
            try core.app.open(target: .workspace(uid: uid, tab: nil))
            core.reread(.workspaces)
        }, done: { self.go(.workspace) })
    }

    /// The workspace that was asked for is there.
    func arrived() {
        guard wanted else { return }
        wanted = false
        if case .host = top { move(.terminal) }
    }

    /// The host needs something before it can be used, which its page is for.
    func showHost(_ id: String) {
        guard wanted, top == .terminal else { return }
        move(.host(id))
    }

    func lookAround() {
        run({ [core] in
            try core.app.lookAround()
            core.reread(.workspaces)
        }, done: {
            self.wanted = true
            self.move(.terminal)
        })
    }

    private nonisolated static let actions = DispatchQueue(label: "goatty.act", qos: .userInitiated)

    /// Change the open workspace. What starts or ends something waits for its host, the rest is quick and stays in order.
    func act(_ action: WorkspaceAction) {
        switch action {
        case .newTab, .duplicateTab, .split, .newFloating, .closeTab, .closeOthers, .endDetached, .closePane:
            run { [core] in
                try core.app.act(action: action)
                core.reread(.workspaces)
            }
        default:
            Self.actions.async { [core] in
                do { try core.app.act(action: action) } catch { DispatchQueue.main.async { self.say(error.words) } }
                core.reread(.workspaces)
            }
        }
    }

    /// Several that belong together, one after the other.
    func actAll(_ all: [WorkspaceAction]) {
        run { [core] in
            for a in all { try core.app.act(action: a) }
            core.reread(.workspaces)
        }
    }

    /// One of goatty's actions that needs no terminal. False: it isn't one.
    @discardableResult
    func does(_ name: String) -> Bool {
        switch name {
        case "open_settings": go(.settings)
        case "reload_shells": if let host = setupHost { reloadShells(host) } else { say("There's no host yet.") }
        case "switch_workspace": goTo(.home)
        case "command_palette": finder = .everything
        case "connect_to_host": if core.hosts.isEmpty { go(.addHost) } else { finder = .hosts }
        case "new_workspace": asking = .newWorkspace(host: core.workspace?.hosts.first?.hostId)
        case "next_workspace", "previous_workspace":
            run({ [core] in
                let there = core.app.stepWorkspace(by: name == "next_workspace" ? 1 : -1)
                core.reread(.workspaces)
                return there
            }, done: { if $0 { self.move(.terminal) } else { self.say("There's no other workspace.") } })
        case "rename_workspace": if let ws = core.workspace { asking = .rename(uid: ws.uid, name: ws.name) }
        case "close_workspace": if let ws = core.workspace { asking = .close(uid: ws.uid, name: ws.name) }
        case "show_recent_notifications": go(.notices)
        case "press_notification_button": if let n = toasts.first ?? core.notices.first { follow(n) } else { say("No notifications") }
        case "dismiss_notifications": dismissAll()
        default: return false
        }
        return true
    }

    // ---- notices ----

    private static let mostToasts = 3

    func dismissAll() {
        withAnimation { toasts = [] }
        run { [core] in
            core.app.dismissNotices()
            core.reread(.workspaces)
        }
    }

    func dismiss(_ n: Notice) { withAnimation { toasts.removeAll { $0 == n } } }

    /// To where a notice came from.
    func follow(_ n: Notice) {
        withAnimation { toasts.removeAll { $0.key == n.key } }
        open(.session(host: n.hostId, session: n.session))
    }

    func toast(_ n: Notice) {
        withAnimation(.spring(duration: 0.35)) { toasts = Array(([n] + toasts.filter { $0.key != n.key }).prefix(Self.mostToasts)) }
        Task {
            // Somebody who waits stays until it's answered.
            try? await Task.sleep(for: .seconds(n.kind == .waiting ? 20 : 7))
            dismiss(n)
        }
    }

    /// Something a program in a terminal did.
    private func happened(_ pane: UInt64, _ event: PaneEvent) {
        let shown = top == .terminal && terminal?.shows(pane) == true
        switch event {
        case .bell: if shown { UINotificationFeedbackGenerator().notificationOccurred(.warning) }
        case .copy(let text, let notify):
            copy(text)
            let who = shown ? "A program" : core.panes.first { $0.id == pane }?.label ?? "A program"
            if notify { say("\(who) copied \(text.count) characters") }
        case .copyDenied: say("A program tried to use the clipboard. The settings don't allow it.")
        case .commandLine(let text): commandLine.send((pane, text))
        // The core takes what ended out of its tab.
        case .watching, .exited: break
        }
    }

    // ---- coming in ----

    @ObservationIgnored private var started = false

    /// What a notification or a link asked for while the app was locked.
    @ObservationIgnored private var asked: (() -> Void)?

    func enter(_ what: @escaping () -> Void) {
        // The place somebody pointed at comes before the one of last time.
        started = true
        if lock.locked { asked = what } else { what() }
    }

    /// Where the app goes by itself, once it may.
    func start() {
        if let what = asked {
            asked = nil
            return what()
        }
        if started { return }
        started = true
        let pinned = core.settings.pinned != nil
        guard let resume = core.app.resume() else { return forgetLastScreen(core) }
        // Whoever left from the start screen comes back to it.
        guard pinned || core.prefs.bool(forKey: Self.inTerminal) else { return }
        resuming = resume
        run({ [core] in
            try core.app.open(target: .workspace(uid: resume.uid, tab: resume.tab))
            core.reread(.workspaces)
        }, done: {
            self.wanted = true
            self.move(.terminal)
        })
    }

    // ---- the background ----

    private static let inTerminal = "in_terminal"

    /// The connections were closed after a while in the background.
    @ObservationIgnored private var rested = false

    /// `done` when they're closed, on the main thread.
    func rest(_ done: @escaping @MainActor () -> Void = {}) {
        rested = true
        run({ [core] in core.app.rest() }, done: done)
    }

    /// The user said so: nothing connects again by itself.
    func disconnectAll() {
        let on = core.hosts.computers().filter { $0.phase != .idle }.map(\.host.id)
        for id in on { left.formUnion(core.hosts.ways(id).map(\.host.id)) }
        run { [core] in on.forEach { core.app.disconnect(id: $0) } }
    }

    /// The app is on screen again.
    func returned() {
        guard rested else { return }
        rested = false
        guard stack.contains(.terminal) else { return }
        // It connects again by itself, unless that was too long ago to still be of interest.
        if let resume = core.app.resume() { resuming = resume } else {
            goTo(.home)
            run { [core] in core.app.leaveWorkspace() }
        }
    }

    /// The app leaves the screen.
    func leave() {
        // It never got past the lock: where it was last time still counts.
        guard started, asked == nil else { return }
        let there = stack.contains(.terminal)
        core.prefs.set(there, forKey: Self.inTerminal)
        if top == .terminal, let terminal, core.workspace != nil { keepLastScreen(core, terminal) } else if !there { forgetLastScreen(core) }
    }
}

extension Screen {
    /// Needs the page's place as well.
    fileprivate var whole: Bool {
        switch self {
        case .workspace, .terminal, .output, .notices: true
        default: false
        }
    }

    /// Needs the whole window.
    var alone: Bool {
        switch self {
        case .terminal, .output: true
        default: false
        }
    }

    /// What a list leads to, not what a page leads to.
    fileprivate var listed: Bool {
        switch self {
        case .host, .settingsOf, .keys, .about, .shellOf, .prompt, .plugins, .backup, .sync, .snippets, .aliases, .expansions, .commands, .addHost: true
        default: false
        }
    }

    /// Steps on the way to a new host.
    fileprivate var isStep: Bool {
        switch self {
        case .addHost, .scan, .pair, .pairNearby, .import, .nextSteps(_, fresh: true), .paired: true
        default: false
        }
    }

    fileprivate var isHostForm: Bool { if case .editHost = self { true } else { false } }
}

/// To the phone's clipboard.
@MainActor func copy(_ text: String) { UIPasteboard.general.string = text }
