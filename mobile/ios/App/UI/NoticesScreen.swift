import SwiftUI

extension NoticeKind {
    func icon() -> Icon {
        switch self {
        case .waiting: .hand
        case .done: .circleCheck
        case .failed: .circleX
        case .program: .bell
        }
    }

    @MainActor func tint() -> Color {
        switch self {
        case .waiting: goatty.warning.c
        case .done: goatty.success.c
        case .failed: goatty.danger.c
        case .program: goatty.accentText.c
        }
    }
}

struct NoticesScreen: View {
    let state: AppState

    var body: some View {
        NoticesPage(
            notices: state.core.notices, hosts: state.core.hosts,
            onBack: { state.back() }, onOpen: { state.follow($0) }, onClear: { state.dismissAll() }
        )
    }
}

struct NoticesPage: View {
    let notices: [Notice]
    let hosts: [HostView]
    var onBack: () -> Void = {}
    var onOpen: (Notice) -> Void = { _ in }
    var onClear: () -> Void = {}

    var body: some View {
        Page("Notifications", onBack: onBack) {
            if notices.isEmpty {
                EmptyNote(.bell, "Nothing new", "Agents that wait or finish show up here.")
            } else {
                RowGroup {
                    ForEach(notices) { row($0) }
                }
            }
        }
        .actions {
            if !notices.isEmpty { IconAction(.trash, "Dismiss all", action: onClear) }
        }
    }

    private func row(_ n: Notice) -> some View {
        Item(n.name(), onClick: { onOpen(n) })
            .leading { IconTile(n.kind.icon(), tint: n.kind.tint()) }
            .below { about(n) }
    }

    private func about(_ n: Notice) -> some View {
        let text = n.text()
        return VStack(alignment: .leading, spacing: 3) {
            if !text.isEmpty { Text(text).style(.bodyMedium, goatty.muted.c).lineLimit(3) }
            Facts {
                if let host = hosts.first(where: { $0.host.id == n.hostId }) { HostFact(host: host, hosts: hosts) }
                Fact(.history, ago(n.at))
            }
        }
    }
}

/// Something happened in another tab.
struct Toasts: View {
    let toasts: [Notice]
    let hosts: [HostView]
    var onOpen: (Notice) -> Void = { _ in }
    var onDismiss: (Notice) -> Void = { _ in }

    var body: some View {
        VStack(spacing: 6) {
            ForEach(toasts) { n in
                Toast(n: n, hosts: hosts, onOpen: onOpen, onDismiss: onDismiss)
                    .transition(.move(edge: .top).combined(with: .opacity))
            }
        }
        .frame(maxWidth: 420).padding(8)
    }
}

private struct Toast: View {
    let n: Notice
    let hosts: [HostView]
    let onOpen: (Notice) -> Void
    let onDismiss: (Notice) -> Void
    /// How far a finger has pushed it.
    @State private var pushed = CGSize.zero

    private var more: String {
        let text = n.text()
        if !text.isEmpty { return text }
        guard let host = hosts.first(where: { $0.host.id == n.hostId }) else { return "" }
        return hosts.nameOf(host.host)
    }

    var body: some View {
        HStack(spacing: 12) {
            Glyph(n.kind.icon(), size: 20, tint: n.kind.tint())
            words
            IconAction(.x, "Dismiss") { onDismiss(n) }
        }
        .padding(.leading, 14).padding(.trailing, 4).padding(.vertical, 6)
        .plate(goatty.toast.c, Round.large).shadow(color: .black.opacity(0.25), radius: 6, y: 3)
        .contentShape(.rect)
        .onTapGesture { onOpen(n) }
        .offset(pushed)
        .gesture(swipe)
    }

    private var words: some View {
        let second = more
        return VStack(alignment: .leading, spacing: 0) {
            Text(n.name()).style(.bodyLarge, goatty.text.c).lineLimit(2)
            if !second.isEmpty { Text(second).style(.bodyMedium, goatty.muted.c).lineLimit(2) }
        }
        .multilineTextAlignment(.leading).frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine).accessibilityAddTraits(.isButton)
        .accessibilityAction { onOpen(n) }
    }

    /// Up or to a side, and it's gone.
    private var swipe: some Gesture {
        // Measured on the screen: the toast moves with the finger.
        DragGesture(minimumDistance: 12, coordinateSpace: .global)
            .onChanged { drag in
                let by = drag.translation
                pushed = abs(by.width) > abs(by.height) ? CGSize(width: by.width, height: 0) : CGSize(width: 0, height: min(0, by.height))
            }
            .onEnded { drag in
                let to = drag.predictedEndTranslation
                if abs(pushed.width) > 80 || pushed.height < -30 || abs(to.width) > 220 && pushed.width != 0 || to.height < -100 && pushed.height != 0 {
                    onDismiss(n)
                } else {
                    withAnimation(.spring(duration: 0.25)) { pushed = .zero }
                }
            }
    }
}
