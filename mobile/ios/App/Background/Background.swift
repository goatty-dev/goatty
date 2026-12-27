import Combine
import UIKit

extension [HostView] {
    /// Hosts whose connection is worth staying alive for. The demo is inside the app.
    func held() -> [HostView] {
        computers().filter { h in
            if h.host.id == DEMO { return false }
            switch h.phase {
            case .connected, .reconnecting: return true
            default: return false
            }
        }
    }
}

/// What happens while nobody looks. The phone gives an app about half a minute
/// after it left the screen. Whoever only looked something up elsewhere comes
/// back to a live terminal; for all others the connections are closed cleanly
/// before the time is up, and the shells go on at the host.
@MainActor
final class Background {
    private let state: AppState
    private let notifications: Notifications
    private var subscriptions = Set<AnyCancellable>()
    private var task = UIBackgroundTaskIdentifier.invalid
    private let end = Later()

    init(_ state: AppState) {
        self.state = state
        notifications = Notifications(state)
        let core = state.core
        core.told.sink { [weak self] n in if n.system { self?.notifications.show(n) } }.store(in: &subscriptions)
        core.over.sink { [weak self] key in self?.notifications.remove(key) }.store(in: &subscriptions)
    }

    func entered() {
        end.cancel()
        over()
        state.core.toFront(true)
        state.returned()
    }

    func left() {
        state.core.toFront(false)
        guard !state.core.hosts.held().isEmpty else { return }
        task = UIApplication.shared.beginBackgroundTask(withName: "goatty") { [weak self] in
            // Sooner than expected: this is the last moment.
            MainActor.assumeIsolated { self?.over() }
        }
        guard task != .invalid else { return state.rest() }
        let time = min(UIApplication.shared.backgroundTimeRemaining, 60)
        end.after(max(1, time - 6)) { [weak self] in self?.rest() }
    }

    private func rest() {
        state.rest { [weak self] in
            // What says goodbye to the hosts is on its way.
            self?.end.after(1) { self?.over() }
        }
    }

    private func over() {
        guard task != .invalid else { return }
        UIApplication.shared.endBackgroundTask(task)
        task = .invalid
    }
}
