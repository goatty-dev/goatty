import SwiftUI

/// Which setting the search leads to: its page shows it, and it lights up.
@MainActor @Observable
final class Aim {
    var at: String?

    /// The environment's one is made outside of the main thread's rules.
    nonisolated init() {}
}

private struct AimKey: EnvironmentKey { static let defaultValue = Aim() }

extension EnvironmentValues {
    var aim: Aim {
        get { self[AimKey.self] }
        set { self[AimKey.self] = newValue }
    }
}

/// A row the search can lead to.
@MainActor
struct Aimed<Content: View>: View {
    private let title: String
    private let content: Content
    @Environment(\.aim) private var aim
    @Environment(\.onTop) private var onTop
    @State private var spot = Spot()
    @State private var glow = 0.0

    init(title: String, @ViewBuilder content: () -> Content) {
        self.title = title
        self.content = content()
    }

    var body: some View {
        let meant = onTop && aim.at == title
        content
            .background { RowMarker(spot: spot) }
            .overlay { goatty.accent.c.opacity(glow * 0.25).allowsHitTesting(false) }
            .task(id: meant) {
                if meant { await show() }
            }
    }

    private func show() async {
        // Until the page has slid in and has its sizes.
        try? await Task.sleep(for: .milliseconds(450))
        if Task.isCancelled { return }
        spot.show()
        withAnimation(.easeInOut(duration: 0.25)) { glow = 1 }
        try? await Task.sleep(for: .milliseconds(850))
        withAnimation(.easeInOut(duration: 0.9)) { glow = 0 }
        try? await Task.sleep(for: .milliseconds(900))
        if Task.isCancelled { return }
        aim.at = nil
    }
}

/// Where a row is, in the list that scrolls.
private final class Spot {
    weak var view: UIView?

    @MainActor func show() {
        guard let view else { return }
        var up = view.superview
        while let next = up, !(next is UIScrollView) { up = next.superview }
        guard let scroll = up as? UIScrollView else { return }
        let row = view.convert(view.bounds, to: scroll)
        let inset = scroll.adjustedContentInset
        let height = scroll.bounds.height - inset.top - inset.bottom
        // With some of what's around it, not at the very edge.
        let around = min(200, max(0, (height - row.height) / 2))
        scroll.scrollRectToVisible(row.insetBy(dx: 0, dy: -around), animated: !UIAccessibility.isReduceMotionEnabled)
    }
}

/// An empty view behind a row, to find it by.
private struct RowMarker: UIViewRepresentable {
    let spot: Spot

    func makeUIView(context: Context) -> UIView {
        let view = UIView()
        view.isUserInteractionEnabled = false
        spot.view = view
        return view
    }

    func updateUIView(_ view: UIView, context: Context) { spot.view = view }
}
