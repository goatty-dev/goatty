import SwiftUI

@main
struct GoattyApp: SwiftUI.App {
    @UIApplicationDelegateAdaptor private var delegate: Delegate
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            switch delegate.running {
            case .success(let r): Root(state: r.state, front: r.front).onOpenURL { r.follow($0) }
            case .failure(let why): Broken(why: why)
            }
        }
        .onChange(of: phase, initial: true) { was, now in
            guard case .success(let r) = delegate.running else { return }
            r.moved(from: was, to: now)
        }
        // On an iPad these would take shortcuts away from the terminal.
        .commands {
            CommandGroup(replacing: .newItem) {}
            CommandGroup(replacing: .saveItem) {}
            CommandGroup(replacing: .printItem) {}
            CommandGroup(replacing: .appSettings) {}
            CommandGroup(replacing: .textFormatting) {}
            CommandGroup(replacing: .toolbar) {}
            CommandGroup(replacing: .sidebar) {}
            CommandGroup(replacing: .help) {}
        }
    }
}

final class Delegate: NSObject, UIApplicationDelegate {
    /// The core and where the user is in the app, or why it couldn't start.
    @MainActor private(set) lazy var running = Result { try Running() }

    func application(_ application: UIApplication, didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        plainFields()
        // Notifications that opened the app are handed over right after this.
        _ = running
        return true
    }
}

/// The app while it runs.
@MainActor
final class Running {
    let state: AppState
    let front: Front
    let background: Background
    private var inFront = false

    /// The one there is, for the tests.
    private(set) static weak var app: Running?

    init() throws {
        let core = try Core()
        Palette.shared.set(core.colors)
        state = AppState(core)
        front = Front(state)
        background = Background(state)
        Self.app = self
    }

    /// A link: it only leads somewhere.
    func follow(_ url: URL) { state.enter { [state] in state.follow(url.absoluteString) } }

    func moved(from: ScenePhase, to: ScenePhase) {
        switch to {
        case .active:
            if !inFront {
                inFront = true
                state.lock.returned(state.core.settings.appLock)
                background.entered()
            }
            front.veiled = false
        case .inactive:
            // What the app switcher shows. A lock that shows everything there wouldn't be one.
            front.veiled = inFront && (state.core.settings.hideInSwitcher || state.core.settings.appLock != .off)
        case .background:
            guard inFront else { return }
            inFront = false
            state.leave()
            state.lock.left()
            background.left()
        @unknown default: break
        }
    }
}
