import SwiftUI
import UserNotifications

/// The app asked by itself, and it does that once.
private let ASKED = "asked_for_notifications"

func notificationsAllowed() async -> Bool {
    let status = await UNUserNotificationCenter.current().notificationSettings().authorizationStatus
    return status == .authorized || status == .provisional || status == .ephemeral
}

/// Asks the phone to let notifications through. If the phone doesn't ask
/// anymore, because they were refused before, `refused` is what's left: only
/// its settings help then.
@MainActor func askNotificationPermission(refused: @escaping @MainActor () -> Void, answered: @escaping @MainActor () -> Void = {}) {
    Task { @MainActor in
        let center = UNUserNotificationCenter.current()
        switch await center.notificationSettings().authorizationStatus {
        case .notDetermined:
            _ = try? await center.requestAuthorization(options: [.alert, .sound, .badge])
            answered()
        case .denied:
            refused()
        default:
            answered()
        }
    }
}

/// The first time a terminal of a host is on screen, and only then: before
/// that nobody knows what it's for. `ready`: nothing else wants attention.
@MainActor
struct AskForNotifications: View {
    let state: AppState
    let ready: Bool
    @State private var over: Bool
    @State private var open = false

    init(state: AppState, ready: Bool) {
        self.state = state
        self.ready = ready
        _over = State(initialValue: state.core.prefs.bool(forKey: ASKED))
    }

    private struct Wait: Equatable {
        let ready: Bool
        let over: Bool
    }

    var body: some View {
        // Nothing to see: it's only here to ask.
        Color.clear.frame(width: 0, height: 0).accessibilityHidden(true)
            .task(id: Wait(ready: ready, over: over)) {
                guard ready, !over, !open else { return }
                if await notificationsAllowed() {
                    over = true
                    return
                }
                // Whoever comes to type one command is looking at the prompt now.
                try? await Task.sleep(for: .milliseconds(1500))
                if !Task.isCancelled { open = true }
            }
            .bottom($open) { leave in
                NotificationSheet(leave: leave) { open = false }
            }
            .onChange(of: open) {
                guard !open else { return }
                state.core.prefs.set(true, forKey: ASKED)
                over = true
            }
    }
}

/// What for, then the phone's own question. In a `.bottom`.
@MainActor
struct NotificationSheet: View {
    let leave: (@escaping () -> Void) -> Void
    let onDone: () -> Void
    @State private var refused = false

    init(leave: @escaping (@escaping () -> Void) -> Void, onDone: @escaping () -> Void) {
        self.leave = leave
        self.onDone = onDone
    }

    var body: some View {
        VStack(spacing: 10) {
            IconTile(.bell, tint: goatty.accentTone.icon.c, size: 60, back: goatty.accentTone.container.c)
            Text(refused ? "Your phone keeps goatty silent" : "Know when you're needed")
                .style(.titleLarge, goatty.text.c).multilineTextAlignment(.center).padding(.top, 6)
            Text(refused ? "Turn notifications on in the phone's settings." : "goatty tells you when an agent has a question or is done.")
                .style(.bodyLarge, goatty.muted.c).multilineTextAlignment(.center)
            buttons.padding(.top, 10)
        }
        .padding(.horizontal, 20).padding(.bottom, 8).frame(maxWidth: .infinity)
    }

    private var buttons: some View {
        VStack(spacing: 8) {
            if refused {
                PrimaryButton("Phone settings", .sliders, wide: true) {
                    openNotificationSettings()
                    leave(onDone)
                }
            } else {
                PrimaryButton("Allow", .bell, wide: true) {
                    askNotificationPermission(refused: { refused = true }, answered: { leave(onDone) })
                }
            }
            QuietButton("Not now", .x, wide: true) { leave(onDone) }
        }
    }
}
