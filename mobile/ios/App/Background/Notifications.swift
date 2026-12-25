import UIKit
import UserNotifications

extension Notice {
    /// What it's about, without a prompt that got into it.
    func name() -> String { cleanName(title) ?? kind.neutral }

    /// The rest of it; nothing when that's only where a shell is.
    func text() -> String { cleanName(body) == nil ? "" : cleanText(body) }
}

private extension NoticeKind {
    /// What a locked phone shows of it.
    var neutral: String {
        switch self {
        case .waiting: "An agent needs you"
        case .done: "An agent is done"
        case .failed: "An agent stopped"
        case .program: "A program has news"
        }
    }
}

/// Agents and programs that have something to say while the app is in the background.
@MainActor
final class Notifications: NSObject, UNUserNotificationCenterDelegate {
    private let center = UNUserNotificationCenter.current()
    private let state: AppState
    private static let kind = "notice"

    init(_ state: AppState) {
        self.state = state
        super.init()
        center.delegate = self
        // What the phone shows instead of the text while it's locked and set to hide it.
        center.setNotificationCategories([UNNotificationCategory(identifier: Self.kind, actions: [], intentIdentifiers: [], hiddenPreviewsBodyPlaceholder: "goatty has news", options: [])])
    }

    func show(_ n: Notice) {
        let core = state.core
        let host = core.hosts.first { $0.host.id == n.hostId }.map { core.hosts.nameOf($0.host) }
        let content = UNMutableNotificationContent()
        // Somebody else may be reading along: names and texts stay out. Nothing can be reworded once the phone is unlocked.
        if core.settings.lockScreenText || UIApplication.shared.isProtectedDataAvailable {
            content.title = n.name()
            content.subtitle = host ?? ""
            content.body = n.text()
        } else {
            content.title = n.kind.neutral
        }
        content.categoryIdentifier = Self.kind
        content.threadIdentifier = "host \(n.hostId)"
        content.sound = .default
        content.interruptionLevel = n.kind == .waiting ? .active : .passive
        content.userInfo = ["host": n.hostId, "session": "\(n.session)"]
        center.add(UNNotificationRequest(identifier: n.key, content: content, trigger: nil)) { if let e = $0 { appLog.warning("notification: \(e)") } }
    }

    /// Seen or answered, here or elsewhere.
    func remove(_ key: String) {
        center.removeDeliveredNotifications(withIdentifiers: [key])
        center.removePendingNotificationRequests(withIdentifiers: [key])
    }

    /// The app shows its own while it's in front, and says so when the phone should as well.
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification) async -> UNNotificationPresentationOptions { [.banner, .list, .sound] }

    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        let info = response.notification.request.content.userInfo
        guard let host = info["host"] as? String, let session = (info["session"] as? String).flatMap(UInt64.init) else { return }
        await MainActor.run { state.enter { [state] in state.open(.session(host: host, session: session)) } }
    }
}
