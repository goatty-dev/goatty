import LocalAuthentication
import SwiftUI

/// Whether the app waits for the phone's owner. While `locked`, nothing of it
/// is on screen, not even behind something else.
@MainActor @Observable
final class Lock {
    private(set) var locked: Bool
    @ObservationIgnored private var leftAt: TimeInterval?
    @ObservationIgnored private let clock: () -> TimeInterval

    /// The prompt is up: it covers the app, which isn't leaving it.
    @ObservationIgnored var asking = false

    /// Asked by itself already. Whoever said no isn't asked again until they come back.
    @ObservationIgnored var offered = false

    /// The clock goes on while the phone sleeps.
    init(_ setting: AppLock, clock: @escaping () -> TimeInterval = { TimeInterval(clock_gettime_nsec_np(CLOCK_MONOTONIC)) / 1e9 }) {
        locked = setting != .off
        self.clock = clock
    }

    func left() {
        if !asking { offered = false }
        if !locked { leftAt = clock() }
    }

    func returned(_ setting: AppLock) {
        guard let minutes = setting.minutes, let leftAt else { return }
        if clock() - leftAt >= minutes * 60 { locked = true }
    }

    func open() {
        locked = false
        leftAt = nil
    }
}

private extension AppLock {
    var minutes: Double? {
        switch self {
        case .off: nil
        case .onOpen: 0
        case .afterMinute: 1
        case .afterFive: 5
        case .afterFifteen: 15
        }
    }
}

/// Without a code on the phone there's nobody to ask, and nothing to lock with.
var hasScreenLock: Bool { LAContext().canEvaluatePolicy(.deviceOwnerAuthentication, error: nil) }

/// Asks for the owner: face, finger, or the phone's own code. True: it's them.
@MainActor func askOwner(_ why: String) async -> Bool { (try? await LAContext().evaluatePolicy(.deviceOwnerAuthentication, localizedReason: why)) == true }

struct LockScreen: View {
    let state: AppState
    @Environment(\.scenePhase) private var phase

    var body: some View {
        Locked(onUnlock: ask).onChange(of: phase, initial: true) {
            guard phase == .active, !state.lock.offered else { return }
            state.lock.offered = true
            ask()
        }
    }

    private func ask() {
        // The code was removed from the phone: this lock can't hold any longer.
        if !hasScreenLock { return state.lock.open() }
        if state.lock.asking { return }
        state.lock.asking = true
        Task {
            let owner = await askOwner("Unlock goatty")
            state.lock.asking = false
            if owner { state.lock.open() }
        }
    }
}

struct Locked: View {
    var onUnlock: () -> Void = {}
    var body: some View {
        VStack(spacing: 20) {
            Logo(size: 96)
            Text("goatty is locked").style(.headlineSmall, goatty.text.c).multilineTextAlignment(.center)
            PrimaryButton("Unlock", .lock, action: onUnlock)
        }
        .padding(24).frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
