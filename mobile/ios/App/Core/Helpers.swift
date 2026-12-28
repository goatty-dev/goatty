import SwiftUI

/// Something that takes a while and gives a value: `themes = await offMain { core.app.themes() }`
func offMain<T>(_ work: @escaping @Sendable () -> T) async -> T {
    await withCheckedContinuation { c in DispatchQueue.global(qos: .userInitiated).async { c.resume(returning: work()) } }
}

func offMain<T>(_ work: @escaping @Sendable () throws -> T) async throws -> T {
    try await withCheckedThrowingContinuation { c in DispatchQueue.global(qos: .userInitiated).async { c.resume(with: Result(catching: work)) } }
}

/// Hands text or a file to another app.
@MainActor func share(_ text: String) { present(UIActivityViewController(activityItems: [text], applicationActivities: nil)) }
@MainActor func share(file: URL) { present(UIActivityViewController(activityItems: [file], applicationActivities: nil)) }

@MainActor private func present(_ sheet: UIActivityViewController) {
    guard let window = UIApplication.shared.connectedScenes.compactMap({ ($0 as? UIWindowScene)?.windows.first { $0.windowLevel == .normal } }).first else { return }
    var top = window.rootViewController
    while let next = top?.presentedViewController, !next.isBeingDismissed { top = next }
    // An iPad shows it at something: the middle has to do.
    sheet.popoverPresentationController?.sourceView = top?.view
    if let view = top?.view { sheet.popoverPresentationController?.sourceRect = CGRect(x: view.bounds.midX, y: view.bounds.midY, width: 0, height: 0) }
    sheet.popoverPresentationController?.permittedArrowDirections = []
    top?.present(sheet, animated: true)
}

/// A web page, in the browser or the app it belongs to. `failed`: there's nothing for it.
@MainActor func openWeb(_ url: String, failed: @escaping @MainActor () -> Void = {}) {
    guard let url = URL(string: url) else { return failed() }
    UIApplication.shared.open(url) { ok in if !ok { failed() } }
}

/// The app's page in the phone's settings.
@MainActor func openPhoneSettings() { openWeb(UIApplication.openSettingsURLString) }
@MainActor func openNotificationSettings() { openWeb(UIApplication.openNotificationSettingsURLString) }

/// The app's version, for people.
var appVersion: String { Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "" }
