import Combine
import Foundation
import GoattyFrames
import Network
import Observation
import UIKit
import os

let appLog = Logger(subsystem: "dev.goatty.mobile", category: "app")

/// The shared core and its state. The core says what changed; the values are
/// read again in the background, and only change on the main thread.
@Observable
final class Core: Platform, @unchecked Sendable {
    @ObservationIgnored let vault = Vault()

    /// What only this app has to remember, and no setting.
    @ObservationIgnored let prefs = UserDefaults.standard
    @ObservationIgnored let dir: URL
    @ObservationIgnored private var made: CoreApp!

    /// The core. Its calls may take their time: anything but reading what it
    /// already knows belongs in `AppState.run`.
    var app: CoreApp { made }

    private(set) var hosts: [HostView] = []
    private(set) var panes: [PaneView] = []
    private(set) var questions: [Question] = []
    private(set) var keys: [SshKey] = []
    private(set) var settings: Settings
    private(set) var colors: UiColors
    private(set) var keyLayout: KeyLayout
    private(set) var modifiers: ModifierStates

    /// The open workspace.
    private(set) var workspace: WorkspaceView?

    /// Where the app is on its way to.
    private(set) var opening: Opening?

    /// What the start screen shows. Only kept up to date while somebody looks, see `watching`.
    private(set) var start: StartView
    private(set) var notices: [Notice] = []

    /// How the shells of a host are set up, for those somebody asked about.
    private(set) var setups: [String: HostSetup] = [:]

    /// The settings that hosts share. Only kept up to date while somebody looks, see `watching`.
    private(set) var sync = SyncView(on: false, busy: false, offers: [], hosts: [], conflicts: [], devices: [], trusted: [])

    /// Nil: the phone hasn't said anything yet.
    private(set) var network: NetworkState?

    /// Whether the app is in front.
    private(set) var inFront = false

    /// Something to tell the user now. On the main thread, like the two below.
    @ObservationIgnored let told = PassthroughSubject<Notice, Never>()

    /// The key of a notice that has been seen or answered.
    @ObservationIgnored let over = PassthroughSubject<String, Never>()

    /// Bells, clipboard writes and the like, with the pane they're from.
    @ObservationIgnored let events = PassthroughSubject<(UInt64, PaneEvent), Never>()

    /// After any of the values above changed.
    @ObservationIgnored let updated = PassthroughSubject<Void, Never>()

    init() throws {
        #if DEBUG
        goatty_start_log(true)
        #else
        goatty_start_log(false)
        #endif
        guard goatty_layout_version() == Int32(DisplayList.layout) else {
            throw PlatformError.Failed(why: "The app and its core don't fit together. Install the app again.")
        }
        let files = FileManager.default
        dir = try files.url(for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true).appendingPathComponent("core")
        // The keychain outlives the app: what's in it at the first start is from one that was deleted.
        if !files.fileExists(atPath: dir.path) { vault.clear() }
        try files.createDirectory(at: dir, withIntermediateDirectories: true)
        let ready = Ready()
        let app = try CoreApp(config: AppConfig(dir: dir.path, device: UIDevice.current.name), platform: ready)
        #if !DEBUG
        // Earlier builds offered the demo, and it may still be among the hosts.
        try? app.forgetHost(id: DEMO)
        #endif
        settings = app.settings()
        colors = app.colors()
        keyLayout = app.keyLayout()
        modifiers = app.modifiers()
        start = app.startView()
        made = app
        hosts = app.hosts()
        panes = app.panes()
        questions = app.questions()
        keys = app.keys()
        workspace = app.workspace()
        opening = app.opening()
        notices = app.recentNotices()
        ready.core = self
        watchNetwork()
    }

    // ---- reading ----

    /// One topic after the other, and what comes meanwhile counts once.
    @ObservationIgnored private let reader = DispatchQueue(label: "goatty.read", qos: .userInitiated)
    @ObservationIgnored private let waiting = Mutex<Set<Topic>>([])

    /// Reading and handing over are one step: what was read first must not replace what was read last.
    @ObservationIgnored private let reading = NSRecursiveLock()
    @ObservationIgnored private var count = 0
    @ObservationIgnored private var shown: [String: Int] = [:]
    @ObservationIgnored private let watchers = Mutex<[Watched: Int]>([:])

    enum Watched: Sendable { case start, sync }

    /// Somebody looks at it now, or doesn't any longer. For views: `.watching(core, .start)`.
    func watch(_ what: Watched, _ on: Bool) {
        let first = watchers.with { w -> Bool in
            w[what, default: 0] += on ? 1 : -1
            return on && w[what] == 1
        }
        // What happened while nobody looked.
        if first { reader.async { [self] in what == .start ? read(.workspaces) : readSync() } }
    }

    private func isWatched(_ what: Watched) -> Bool { watchers.with { $0[what, default: 0] > 0 } }

    private func read(_ topic: Topic) {
        reading.lock()
        defer { reading.unlock() }
        let app = self.app
        switch topic {
        case .hosts:
            set(\.hosts, app.hosts())
            readSync()
            readWorkspaces()
        case .panes:
            set(\.panes, app.panes())
            set(\.hosts, app.hosts())
            readWorkspaces()
        case .workspaces:
            set(\.notices, app.recentNotices())
            readWorkspaces()
        case .questions: set(\.questions, app.questions())
        case .keys: set(\.keys, app.keys())
        case .settings:
            set(\.settings, app.settings())
            set(\.colors, app.colors())
            set(\.keyLayout, app.keyLayout())
        case .modifiers: set(\.modifiers, app.modifiers())
        case .setup:
            set(\.setups, Dictionary(app.setups().map { ($0.hostId, $0) }, uniquingKeysWith: { $1 }))
            readSync()
        }
    }

    private func readSync() {
        reading.lock()
        defer { reading.unlock() }
        if isWatched(.sync) { set(\.sync, app.sync()) }
    }

    private func readWorkspaces() {
        // In this order: whoever sees that it's over finds the workspace there.
        set(\.workspace, app.workspace())
        set(\.opening, app.opening())
        if isWatched(.start) { set(\.start, app.startView()) }
    }

    /// Hands a value over to the main thread, unless a newer one is there already.
    private func set<T: Equatable>(_ path: ReferenceWritableKeyPath<Core, T>, _ value: T) {
        count += 1
        let at = count
        let name = "\(path.hashValue)"
        onMain { [self] in
            guard shown[name, default: 0] < at else { return }
            shown[name] = at
            // Everybody who read it is told, so only when there's something to tell.
            if self[keyPath: path] != value {
                self[keyPath: path] = value
                updated.send()
            }
        }
    }

    /// Read `topic` now, for something the user just did. On the main thread
    /// it's there right after; elsewhere before what's sent to it next.
    func reread(_ topic: Topic) { read(topic) }

    /// Changes the settings and saves them.
    func change(_ change: (inout Settings) -> Void) {
        var new = app.settings()
        change(&new)
        do { try app.setSettings(settings: new) } catch { appLog.warning("settings: \(error)") }
        read(.settings)
    }

    // ---- the front ----

    /// What the core still has to hear of it, in the order it happened.
    @ObservationIgnored private let foreground = DispatchQueue(label: "goatty.front", qos: .userInitiated)

    func toFront(_ on: Bool) {
        inFront = on
        foreground.async { [app] in app.setForeground(on: on) }
        updated.send()
    }

    // ---- panes ----

    @ObservationIgnored private let views = Mutex<[UInt64: (by: ObjectIdentifier, onDirty: @Sendable () -> Void)]>([:])

    /// The view of `by` shows the pane from now on. `onDirty` is called on the core's threads.
    func watchPane(_ pane: UInt64, by: AnyObject, _ onDirty: @escaping @Sendable () -> Void) {
        let by = ObjectIdentifier(by)
        views.with { $0[pane] = (by, onDirty) }
    }

    /// Nothing happens if another view shows the pane by now: the new one is often made before the old one goes.
    func unwatchPane(_ pane: UInt64, by: AnyObject) {
        let by = ObjectIdentifier(by)
        views.with { if $0[pane]?.by == by { $0[pane] = nil } }
    }

    @ObservationIgnored private let showing = DispatchQueue(label: "goatty.show", qos: .userInitiated)

    /// The panes on screen, the only ones that are sent all of their output.
    /// One after the other: an older list must not replace a newer one.
    func showPanes(_ panes: [Shown]) { showing.async { [app] in app.setVisible(panes: panes) } }

    // ---- the network ----

    @ObservationIgnored private let monitor = NWPathMonitor()

    private func watchNetwork() {
        var known: NetworkState?
        var place = ""
        monitor.pathUpdateHandler = { [weak self] path in
            guard let self else { return }
            let online = path.status == .satisfied
            let now = NetworkState(online: online, metered: path.isExpensive || path.isConstrained, cellular: path.usesInterfaceType(.cellular))
            // The way out: another interface or another router is another network.
            let here = online ? "\(path.availableInterfaces.first?.name ?? "") \(path.gateways)" : place
            let moved = online && known != nil && (known?.online == false || here != place)
            if now == known, !moved { return }
            known = now
            place = here
            app.setNetwork(state: now, switched: moved)
            onMain { [self] in
                if self.network != now { self.network = now }
                self.updated.send()
            }
        }
        monitor.start(queue: DispatchQueue(label: "goatty.network"))
    }

    // ---- Platform: called from the core's threads ----

    func changed(topic: Topic) {
        guard waiting.with({ $0.insert(topic).inserted }) else { return }
        reader.async { [self] in
            waiting.with { _ = $0.remove(topic) }
            read(topic)
        }
    }

    func paneDirty(pane: UInt64) { views.with { $0[pane]?.onDirty }?() }
    func paneEvent(pane: UInt64, event: PaneEvent) { DispatchQueue.main.async { [self] in events.send((pane, event)) } }
    func notice(notice: Notice) { DispatchQueue.main.async { [self] in told.send(notice) } }
    func noticeOver(key: String) { DispatchQueue.main.async { [self] in over.send(key) } }

    func secretGet(name: String, interactive: Bool) throws -> Data? { try guarded { try vault.get(name) } }
    func secretPut(name: String, value: Data) throws { try guarded { try vault.put(name, value) } }
    func secretDelete(name: String) { vault.delete(name) }
    func createKey(id: String) throws -> Data { try guarded { try vault.createKey(id) } }
    func deleteKey(id: String) { vault.deleteKey(id) }
    func sign(id: String, data: Data) throws -> Data { try guarded { try vault.sign(id, data) } }

    func tailnetWay(address: String) -> TailnetWay { Interfaces.tailnetWay(address) }
    func lanWay(address: String) -> UInt64? { Interfaces.lanWay(address) }

    func download(url: String, path: String, progress: Progress) throws {
        try guarded { try Download(to: path, progress).run(url) }
    }

    private func guarded<T>(_ f: () throws -> T) throws -> T {
        do { return try f() } catch let e as PlatformError { throw e } catch {
            appLog.warning("\(error)")
            throw PlatformError.Failed(why: error.localizedDescription)
        }
    }

    /// What the core talks to before the rest of the app is ready.
    private final class Ready: Platform, @unchecked Sendable {
        private let lock = NSCondition()
        private weak var ready: Core?
        private let early = Vault()
        var core: Core? {
            get { lock.withLock { ready } }
            set { lock.withLock { ready = newValue } }
        }
        func changed(topic: Topic) { core?.changed(topic: topic) }
        func paneDirty(pane: UInt64) { core?.paneDirty(pane: pane) }
        func paneEvent(pane: UInt64, event: PaneEvent) { core?.paneEvent(pane: pane, event: event) }
        func notice(notice: Notice) { core?.notice(notice: notice) }
        func noticeOver(key: String) { core?.noticeOver(key: key) }
        func secretGet(name: String, interactive: Bool) throws -> Data? { try core.map { try $0.secretGet(name: name, interactive: interactive) } ?? early.get(name) }
        func secretPut(name: String, value: Data) throws { try core.map { try $0.secretPut(name: name, value: value) } ?? early.put(name, value) }
        func secretDelete(name: String) { early.delete(name) }
        func createKey(id: String) throws -> Data { try core.map { try $0.createKey(id: id) } ?? early.createKey(id) }
        func deleteKey(id: String) { early.deleteKey(id) }
        func sign(id: String, data: Data) throws -> Data { try core.map { try $0.sign(id: id, data: data) } ?? early.sign(id, data) }
        func tailnetWay(address: String) -> TailnetWay { Interfaces.tailnetWay(address) }
        func lanWay(address: String) -> UInt64? { Interfaces.lanWay(address) }
        func download(url: String, path: String, progress: Progress) throws { try core?.download(url: url, path: path, progress: progress) }
    }
}

/// Right away on the main thread, soon from any other.
func onMain(_ what: @escaping () -> Void) {
    if Thread.isMainThread { what() } else { DispatchQueue.main.async(execute: what) }
}

/// A value behind a lock.
final class Mutex<T>: @unchecked Sendable {
    private var value: T
    private let lock = NSLock()
    init(_ value: T) { self.value = value }
    func with<R>(_ use: (inout T) throws -> R) rethrows -> R { try lock.withLock { try use(&value) } }
}

/// A file from the web, for one of the core's threads.
private final class Download: NSObject, URLSessionDownloadDelegate, @unchecked Sendable {
    private let path: String
    private let progress: Progress
    private let done = DispatchSemaphore(value: 0)
    private var failed: Error?

    init(to path: String, _ progress: Progress) {
        self.path = path
        self.progress = progress
    }

    func run(_ from: String) throws {
        guard let url = URL(string: from) else { throw PlatformError.Failed(why: "The address isn't valid.") }
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = 30
        let session = URLSession(configuration: config, delegate: self, delegateQueue: nil)
        session.downloadTask(with: url).resume()
        done.wait()
        session.finishTasksAndInvalidate()
        if let failed { throw failed }
    }

    func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask, didWriteData new: Int64, totalBytesWritten: Int64, totalBytesExpectedToWrite: Int64) {
        if !progress.report(done: UInt64(max(0, totalBytesWritten)), total: UInt64(max(0, totalBytesExpectedToWrite))) {
            failed = PlatformError.Cancelled
            downloadTask.cancel()
        }
    }

    func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask, didFinishDownloadingTo location: URL) {
        let code = (downloadTask.response as? HTTPURLResponse)?.statusCode ?? 0
        do {
            guard code == 200 else { throw PlatformError.Failed(why: "The server answered \(code).") }
            let to = URL(fileURLWithPath: path)
            try? FileManager.default.removeItem(at: to)
            try FileManager.default.moveItem(at: location, to: to)
        } catch { failed = failed ?? error }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        failed = failed ?? error
        done.signal()
    }
}
