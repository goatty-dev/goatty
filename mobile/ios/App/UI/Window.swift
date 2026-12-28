import SwiftUI

/// What the app has room for. It follows the window, never the device: a
/// tablet in split screen is a phone (docs/architecture.md, "Every screen").
enum WindowKind {
    /// A phone: one page, one pane, places at the bottom.
    case compact
    /// A phone on its side: height is what's missing.
    case low
    /// A tablet upright: splits, places at the side.
    case medium
    /// A tablet on its side: list and page next to each other.
    case expanded
}

struct Window: Equatable {
    var width: CGFloat
    var height: CGFloat

    var kind: WindowKind {
        if height < 480 { return .low }
        if width < 600 { return .compact }
        return width < 840 ? .medium : .expanded
    }

    /// Room for more than a phone's screen.
    var wide: Bool { kind == .medium || kind == .expanded }
    var low: Bool { kind == .low }
}

private struct WindowKey: EnvironmentKey { static let defaultValue = Window(width: 390, height: 844) }
private struct BesideKey: EnvironmentKey { static let defaultValue = false }
private struct InGroupKey: EnvironmentKey { static let defaultValue = false }
private struct OnTopKey: EnvironmentKey { static let defaultValue = true }

extension EnvironmentValues {
    /// The app's window now, without the keyboard.
    var window: Window {
        get { self[WindowKey.self] }
        set { self[WindowKey.self] = newValue }
    }

    /// The page lies next to the list it was picked from: there's no way back to show.
    var beside: Bool {
        get { self[BesideKey.self] }
        set { self[BesideKey.self] = newValue }
    }

    /// Rows draw their own background while they're in a `RowGroup`.
    var inGroup: Bool {
        get { self[InGroupKey.self] }
        set { self[InGroupKey.self] = newValue }
    }

    /// The screen is to be seen. A screen under others stays as it is, but has nothing to do.
    var onTop: Bool {
        get { self[OnTopKey.self] }
        set { self[OnTopKey.self] = newValue }
    }
}

extension View {
    /// Keeps `core.start` or `core.sync` up to date while this is to be seen.
    func watching(_ core: Core, _ what: Core.Watched) -> some View { modifier(Watching(core: core, what: what)) }
}

/// What the way back from the screen on top does instead of leaving it: ask, or
/// close a page of its own.
@MainActor
enum WayBack {
    fileprivate static var own: (id: UUID, go: () -> Void)?
    static var stays: Bool { own != nil }
    static func take() -> Bool {
        guard let own else { return false }
        own.go()
        return true
    }
}

extension View {
    /// While `on`, the swipe from the edge does `go` instead of leaving the screen.
    func wayBack(_ on: Bool = true, _ go: @escaping () -> Void) -> some View { modifier(OwnWayBack(on: on, go: go)) }
}

private struct OwnWayBack: ViewModifier {
    let on: Bool
    let go: () -> Void
    @Environment(\.onTop) private var onTop
    @State private var id = UUID()

    func body(content: Content) -> some View {
        content.onChange(of: on && onTop, initial: true) { set(on && onTop) }.onDisappear { set(false) }
    }

    private func set(_ now: Bool) {
        if now { WayBack.own = (id, go) } else if WayBack.own?.id == id { WayBack.own = nil }
    }
}

private struct Watching: ViewModifier {
    let core: Core
    let what: Core.Watched
    @Environment(\.onTop) private var onTop
    @State private var on = false

    func body(content: Content) -> some View {
        content.onAppear { set(onTop) }.onDisappear { set(false) }.onChange(of: onTop) { set(onTop) }
    }

    private func set(_ new: Bool) {
        guard new != on else { return }
        on = new
        core.watch(what, new)
    }
}
