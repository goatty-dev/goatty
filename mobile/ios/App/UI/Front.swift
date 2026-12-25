import SwiftUI

/// What lies over the whole app, sheets and dialogs included: messages, the
/// core's questions, the lock, and what hides the app in the switcher. It has
/// a window of its own, which lets everything else through.
@MainActor @Observable
final class Front {
    @ObservationIgnored private let state: AppState
    @ObservationIgnored private var window: PassWindow?
    @ObservationIgnored private weak var main: UIWindow?

    /// The app is leaving the screen, and nobody is to see what's on it.
    var veiled = false { didSet { settle() } }

    /// Where messages are, in the window.
    @ObservationIgnored fileprivate var places: [Said: CGRect] = [:]

    /// A place counts only as long as something is said there: the last a view
    /// tells of its place may come when it's gone.
    private func takes(_ point: CGPoint) -> Bool {
        places.contains { what, at in
            at.contains(point) && (what == .toasts ? !state.toasts.isEmpty : state.message != nil && !state.lock.locked)
        }
    }

    init(_ state: AppState) { self.state = state }

    /// The app has its window.
    func attach(_ main: UIWindow) {
        guard self.main !== main, let scene = main.windowScene else { return }
        self.main = main
        let over = PassWindow(windowScene: scene)
        over.windowLevel = .normal + 1
        over.backgroundColor = .clear
        let host = UIHostingController(rootView: Over(state: state, front: self))
        host.view.backgroundColor = .clear
        over.rootViewController = host
        over.isHidden = false
        window = over
        over.takes = { [weak self] in self?.takes($0) == true }
        dress()
        // The phone's own setting: the app's windows have the theme's.
        scene.registerForTraitChanges([UITraitUserInterfaceStyle.self]) { [weak self] (s: UIWindowScene, _) in self?.dark(s) }
        dark(scene)
        settle()
    }

    private func dark(_ scene: UIWindowScene) {
        // In the background the system tries both, for the switcher.
        guard scene.activationState != .background else { return }
        let dark = scene.traitCollection.userInterfaceStyle == .dark
        state.run { [core = state.core] in
            core.app.setSystemDark(dark: dark)
            core.reread(.settings)
        }
    }

    /// The system's own parts, such as the keyboard and the clock, go with the theme.
    func dress() {
        let style: UIUserInterfaceStyle = goatty.dark ? .dark : .light
        for w in [main, window] where w?.overrideUserInterfaceStyle != style { w?.overrideUserInterfaceStyle = style }
        for w in [main, window] { w?.tintColor = goatty.accent.ui }
    }

    /// Something in it needs an answer: nothing below it hears anything.
    var modal: Bool { state.lock.locked || !state.core.questions.isEmpty || state.code != nil }

    /// After anything of that changed.
    func settle() {
        guard let window else { return }
        let all = modal || veiled
        guard window.modal != all else { return }
        window.modal = all
        window.rootViewController?.view.accessibilityViewIsModal = all
        if modal {
            hideKeyboard()
            window.makeKey()
        } else if window.isKeyWindow { main?.makeKey() }
    }
}

/// What's said for a moment, and where.
private enum Said { case toasts, message }

private final class PassWindow: UIWindow {
    var modal = false
    var takes: (CGPoint) -> Bool = { _ in false }

    /// Or a tap on a message would take the keyboard away from the terminal.
    override var canBecomeKey: Bool { modal }

    override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
        modal || takes(point) ? super.hitTest(point, with: event) : nil
    }
}

private struct Over: View {
    let state: AppState
    let front: Front
    var body: some View {
        ZStack {
            Messages(state: state, front: front)
            if state.lock.locked {
                // Behind a lock there's nothing, not even in the dark.
                goatty.bg.c.ignoresSafeArea()
                LockScreen(state: state)
            } else {
                PairQuestion(state: state)
                Questions(core: state.core)
            }
            if front.veiled {
                goatty.bg.c.ignoresSafeArea()
                Logo(size: 96)
            }
        }
        .onChange(of: front.modal, initial: true) { front.settle() }
        .modifier(WindowSize())
    }
}

/// What's said for a moment: notices at the top, everything else at the bottom.
private struct Messages: View {
    let state: AppState
    let front: Front
    var body: some View {
        // Over a terminal, the bottom is where one types.
        let low = state.top != .terminal
        VStack(spacing: 8) {
            if !state.toasts.isEmpty {
                Toasts(toasts: state.toasts, hosts: state.core.hosts, onOpen: { state.follow($0) }, onDismiss: { state.dismiss($0) }).modifier(Solid(what: .toasts, front: front))
            }
            if low { Spacer(minLength: 0) }
            if let text = state.message, !state.lock.locked {
                Text(text).style(.bodyMedium, goatty.text.c).padding(.horizontal, 16).padding(.vertical, 14).frame(maxWidth: 560, alignment: .leading)
                    .plate(goatty.toast.c).shadow(color: .black.opacity(0.25), radius: 12, y: 4).padding(.horizontal, 12).padding(.bottom, low ? 72 : 0)
                    .onTapGesture { state.hush() }.modifier(Solid(what: .message, front: front)).transition(.opacity.combined(with: .offset(y: low ? 12 : -12)))
            }
            if !low { Spacer(minLength: 0) }
        }
        .padding(.top, low ? 0 : 44)
    }
}

/// Takes the finger in a window that otherwise lets it through.
private struct Solid: ViewModifier {
    let what: Said
    let front: Front
    func body(content: Content) -> some View {
        content.background {
            GeometryReader { g in
                let at = g.frame(in: .global)
                Color.clear.onAppear { front.places[what] = at }.onChange(of: at) { front.places[what] = at }
            }
        }
        .onDisappear { front.places[what] = nil }
    }
}

/// Puts the window's size into the environment, without the keyboard.
struct WindowSize: ViewModifier {
    @State private var window: Window?
    func body(content: Content) -> some View {
        content.environment(\.window, window ?? Window(width: UIScreen.main.bounds.width, height: UIScreen.main.bounds.height))
            .background { Color.clear.measure { window = Window(width: $0.width, height: $0.height) }.ignoresSafeArea() }
    }
}
