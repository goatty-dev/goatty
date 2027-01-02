import SwiftUI

// What comes over a page. All of it is shown with a modifier at the view it
// belongs to, and closes by setting the binding back:
//
//     .ask($deleting) { Ask("Delete it?", confirm: "Delete", danger: true, onConfirm: { … }, onDismiss: { deleting = false }) { … } }
//     .bottom($open) { leave in … leave { state.go(.keys) } … }
//     .dropdown($more) { MenuItem("Rename", .tag) { naming = true } }
//
// Each has a twin for an optional value: `.ask(of: $host) { host in … }`.

// ---- questions ----

/// A question with a clear way out, in an `.ask`.
struct Ask<Content: View>: View {
    let title: String
    let confirm: String?
    let danger: Bool
    let dismiss: String
    let enabled: Bool
    let outside: Bool
    let choice: Bool
    let onConfirm: () -> Void
    let onDismiss: () -> Void
    let onOther: (() -> Void)?
    let content: Content
    @State private var height: CGFloat = 0

    /// - confirm: Nil: the choices in it answer the question.
    /// - outside: A tap next to it closes it.
    /// - choice: False: there's nothing to decide, only to read.
    /// - onOther: What `dismiss` does, if that's more than closing the question.
    init(
        _ title: String, confirm: String?, danger: Bool = false, dismiss: String = "Cancel", enabled: Bool = true, outside: Bool = true, choice: Bool = true,
        onConfirm: @escaping () -> Void = {}, onDismiss: @escaping () -> Void, onOther: (() -> Void)? = nil, @ViewBuilder content: () -> Content
    ) {
        self.title = title
        self.confirm = confirm
        self.danger = danger
        self.dismiss = dismiss
        self.enabled = enabled
        self.outside = outside
        self.choice = choice
        self.onConfirm = onConfirm
        self.onDismiss = onDismiss
        self.onOther = onOther
        self.content = content()
    }

    var body: some View {
        ZStack {
            goatty.scrim.c.ignoresSafeArea().onTapGesture { if outside { onDismiss() } }.accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 0) {
                Text(title).style(.titleLarge, goatty.text.c).padding(.init(top: 22, leading: 24, bottom: 14, trailing: 24)).accessibilityAddTraits(.isHeader)
                ScrollView {
                    VStack(alignment: .leading, spacing: 12) { content }.padding(.horizontal, 24).frame(maxWidth: .infinity, alignment: .leading).measure { height = $0.height }
                }
                .frame(maxHeight: height).scrollBounceBehavior(.basedOnSize)
                HStack(spacing: 4) {
                    Spacer(minLength: 0)
                    if choice { TextAction(dismiss, color: goatty.muted.c, action: onOther ?? onDismiss) }
                    if let confirm { TextAction(confirm, color: danger ? goatty.dangerTone.front : goatty.accentText.c, enabled: enabled, action: onConfirm) }
                }
                .padding(.init(top: 12, leading: 12, bottom: 12, trailing: 12))
            }
            .plate(goatty.dialog.c, Round.extraLarge).shadow(color: .black.opacity(0.3), radius: 24, y: 8)
            .frame(maxWidth: 420).padding(24).environment(\.inGroup, false).accessibilityAddTraits(.isModal)
        }
        .accessibilityAction(.escape) { onDismiss() }
    }
}

/// Asks for a name, in an `.ask`.
struct NameDialog: View {
    let title: String
    let placeholder: String
    var hint: String?
    var confirm: String
    let onDismiss: () -> Void
    let onName: (String) -> Void
    @State private var name: String

    init(_ title: String, start: String, placeholder: String, hint: String? = nil, confirm: String = "Save", onDismiss: @escaping () -> Void, onName: @escaping (String) -> Void) {
        self.title = title
        self.placeholder = placeholder
        self.hint = hint
        self.confirm = confirm
        self.onDismiss = onDismiss
        self.onName = onName
        _name = State(initialValue: start)
    }

    var body: some View {
        let done = { onName(name.trimmingCharacters(in: .whitespacesAndNewlines)) }
        Ask(title, confirm: confirm, onConfirm: done, onDismiss: onDismiss) {
            Field($name, "Name", placeholder: placeholder, hint: hint, first: true, onGo: done)
                // What's there is replaced by typing.
                .onReceive(NotificationCenter.default.publisher(for: UITextField.textDidBeginEditingNotification)) { ($0.object as? UITextField)?.selectAll(nil) }
        }
    }
}

extension View {
    /// Shows an `Ask` over everything while `open`.
    func ask(_ open: Binding<Bool>, @ViewBuilder _ content: @escaping () -> some View) -> some View { modifier(AskCover(open: open, dialog: content)) }

    func ask<T>(of item: Binding<T?>, @ViewBuilder _ content: @escaping (T) -> some View) -> some View {
        modifier(Held(item: item) { open, last in AskCover(open: open) { if let last { content(last) } } })
    }

    /// A sheet over what's there, as high as it needs to be, or a dialog where a sheet
    /// would hang in the middle of a large window. Its content can `leave`: it closes,
    /// and then something happens.
    func bottom(_ open: Binding<Bool>, @ViewBuilder _ content: @escaping (_ leave: @escaping (@escaping () -> Void) -> Void) -> some View) -> some View {
        modifier(BottomSheet(open: open, sheet: content))
    }

    func bottom<T>(of item: Binding<T?>, @ViewBuilder _ content: @escaping (T, _ leave: @escaping (@escaping () -> Void) -> Void) -> some View) -> some View {
        modifier(Held(item: item) { open, last in BottomSheet(open: open) { leave in if let last { content(last, leave) } } })
    }

    /// What a button with more behind it opens, next to that button. In it: `MenuItem`s.
    func dropdown(_ open: Binding<Bool>, @ViewBuilder _ content: @escaping () -> some View) -> some View { modifier(Dropdown(open: open, items: content)) }

    /// Tells how large it is, now and whenever that changes.
    func measure(_ tell: @escaping (CGSize) -> Void) -> some View {
        background { GeometryReader { g in Color.clear.onAppear { tell(g.size) }.onChange(of: g.size) { tell(g.size) } } }
    }
}

/// Turns an optional value into "open", and keeps the last one while it closes.
private struct Held<T, M: ViewModifier>: ViewModifier {
    @Binding var item: T?
    let show: (Binding<Bool>, T?) -> M
    @State private var last: T?

    init(item: Binding<T?>, show: @escaping (Binding<Bool>, T?) -> M) {
        _item = item
        self.show = show
    }

    func body(content: Content) -> some View {
        content.modifier(show(Binding(get: { item != nil }, set: { if !$0 { item = nil } }), item ?? last))
            .onChange(of: item != nil, initial: true) { if let item { last = item } }
    }
}

/// What comes after something was closed. SwiftUI may tell that it's gone in the middle of an update of its own,
/// and ends the app if the next screen puts the keyboard away in there.
@MainActor private func next(_ then: (() -> Void)?) { if let then { Task { @MainActor in then() } } }

private struct AskCover<Dialog: View>: ViewModifier {
    @Binding var open: Bool
    @ViewBuilder let dialog: () -> Dialog
    /// Nothing of it is left, and there's room for the next one.
    var gone: () -> Void = {}
    @State private var there = false
    @State private var visible = false

    func body(content: Content) -> some View {
        content
            .fullScreenCover(isPresented: $there, onDismiss: gone) {
                dialog().opacity(visible ? 1 : 0).scaleEffect(visible ? 1 : 0.96).presentationBackground(.clear)
                    .onAppear { withAnimation(.easeOut(duration: 0.16)) { visible = true } }
            }
            .onChange(of: open, initial: true) {
                // It fades in, instead of coming up from below like a page.
                var still = Transaction()
                still.disablesAnimations = true
                if open {
                    if !there { withTransaction(still) { there = true } } else { withAnimation(.easeOut(duration: 0.12)) { visible = true } }
                } else if there {
                    withAnimation(.easeIn(duration: 0.12)) { visible = false } completion: { if !open { withTransaction(still) { there = false } } }
                }
            }
    }
}

private struct BottomSheet<Inside: View>: ViewModifier {
    @Binding var open: Bool
    @ViewBuilder let sheet: (@escaping (@escaping () -> Void) -> Void) -> Inside
    @State private var after: (() -> Void)?
    @State private var height: CGFloat = 200
    /// Decided when it opens: a window that changes its size meanwhile doesn't swap it.
    @State private var form: Form?
    @Environment(\.window) private var window

    private enum Form { case sheet, dialog }

    private func opened(as it: Form) -> Binding<Bool> { Binding(get: { open && form == it }, set: { if !$0 { open = false } }) }

    private func gone() {
        let then = after
        after = nil
        next(then)
    }

    private var inside: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                sheet { then in
                    after = then
                    open = false
                }
            }
            .padding(.top, 26).padding(.bottom, 12).measure { height = $0.height }
        }
        .scrollBounceBehavior(.basedOnSize)
    }

    private var dialog: some View {
        ZStack {
            goatty.scrim.c.ignoresSafeArea().onTapGesture { open = false }.accessibilityHidden(true)
            inside.frame(maxHeight: height).plate(goatty.dialog.c, Round.extraLarge).shadow(color: .black.opacity(0.3), radius: 24, y: 8)
                .frame(maxWidth: 460).padding(24).environment(\.inGroup, false).environment(\.window, window).accessibilityAddTraits(.isModal)
        }
        .accessibilityAction(.escape) { open = false }
    }

    func body(content: Content) -> some View {
        content.sheet(isPresented: opened(as: .sheet), onDismiss: gone) {
            inside
            // What doesn't fit scrolls, and the sheet can be pulled up for it.
            .presentationDetents(height > window.height * 0.75 ? [.fraction(0.75), .large] : [.height(max(120, height))])
            .presentationDragIndicator(.visible).presentationBackground(goatty.dialog.c).presentationCornerRadius(Round.extraLarge)
            .environment(\.inGroup, false).environment(\.window, window)
        }
        .modifier(AskCover(open: opened(as: .dialog), dialog: { dialog }, gone: gone))
        .onChange(of: open, initial: true) { form = !open ? nil : window.wide ? .dialog : .sheet }
    }
}

/// What a menu stands on. Since iOS 26 that's the system's glass: a color gets
/// other corners there than the menu around it, and lies in it like a pill.
private struct MenuBack: ViewModifier {
    func body(content: Content) -> some View {
        if #available(iOS 26, *) { content } else { content.presentationBackground(goatty.menu.c) }
    }
}

/// The corners of a menu's rows, which follow those of the menu.
private var menuRow: CGFloat { if #available(iOS 26, *) { Round.large } else { Round.medium } }

private struct AfterMenuKey: EnvironmentKey { static let defaultValue: ((@escaping () -> Void) -> Void)? = nil }
private extension EnvironmentValues {
    var afterMenu: ((@escaping () -> Void) -> Void)? {
        get { self[AfterMenuKey.self] }
        set { self[AfterMenuKey.self] = newValue }
    }
}

private struct Dropdown<Items: View>: ViewModifier {
    @Binding var open: Bool
    @ViewBuilder let items: () -> Items
    @State private var after: (() -> Void)?

    func body(content: Content) -> some View {
        content.popover(isPresented: $open) {
            ScrollView { VStack(alignment: .leading, spacing: 0) { items() }.padding(6).frame(minWidth: 220, maxWidth: 400) }
                .scrollBounceBehavior(.basedOnSize).fixedSize(horizontal: true, vertical: false)
                .presentationCompactAdaptation(.popover).modifier(MenuBack()).environment(\.inGroup, false)
                .environment(\.afterMenu) { then in
                    after = then
                    open = false
                }
                // Only now there's room for what an item opens.
                .onDisappear {
                    let then = after
                    after = nil
                    next(then)
                }
        }
    }
}

/// In a `.dropdown`: closes it, and does something then.
struct MenuItem: View {
    let text: String
    let icon: Icon?
    var danger: Bool
    var enabled: Bool
    var lines: Int
    let onClick: () -> Void
    @Environment(\.afterMenu) private var afterMenu

    init(_ text: String, _ icon: Icon?, danger: Bool = false, enabled: Bool = true, lines: Int = 1, onClick: @escaping () -> Void) {
        self.text = text
        self.icon = icon
        self.danger = danger
        self.enabled = enabled
        self.lines = lines
        self.onClick = onClick
    }

    var body: some View {
        let color = !enabled ? goatty.faint.c : danger ? goatty.dangerTone.front : goatty.text.c
        Button { if let afterMenu { afterMenu(onClick) } else { onClick() } } label: {
            HStack(spacing: 14) {
                if let icon { Glyph(icon, size: 18, tint: danger ? color : goatty.muted.c) }
                Text(text).style(.bodyLarge, color).lineLimit(lines).multilineTextAlignment(.leading)
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 12).padding(.vertical, 8).frame(minHeight: 48).contentShape(.rect)
        }
        .buttonStyle(Pressed(radius: menuRow)).disabled(!enabled).hoverEffect(.highlight)
    }
}

// ---- choices ----

/// One of several things to choose from.
struct Option<T: Equatable> {
    let value: T
    let label: String
    var detail: String?
    var icon: Icon?

    init(_ value: T, _ label: String, _ detail: String? = nil, icon: Icon? = nil) {
        self.value = value
        self.label = label
        self.detail = detail
        self.icon = icon
    }
}

struct SheetTitle: View {
    let text: String
    init(_ text: String) { self.text = text }
    var body: some View { Text(text).style(.titleLarge, goatty.text.c).padding(.horizontal, 20).padding(.bottom, 12).accessibilityAddTraits(.isHeader) }
}

/// A row that shows what's chosen, and lets it be changed.
struct ChoiceRow<T: Equatable>: View {
    let title: String
    let options: [Option<T>]
    let chosen: T
    var icon: Icon?
    let onPick: (T) -> Void
    @State private var open = false

    init(_ title: String, _ options: [Option<T>], chosen: T, icon: Icon? = nil, onPick: @escaping (T) -> Void) {
        self.title = title
        self.options = options
        self.chosen = chosen
        self.icon = icon
        self.onPick = onPick
    }

    var body: some View {
        Item(title, options.first { $0.value == chosen }?.label, icon: icon) {
            // Or the keyboard comes back over it once something is chosen.
            hideKeyboard()
            open = true
        }
        .trailing { Glyph(.chevronsUpDown, size: 16, tint: goatty.faint.c).padding(.trailing, 6) }
        .choice($open, title, options, chosen: chosen, onPick: onPick)
    }
}

extension View {
    /// One of several, in a sheet on a phone. Where there's room it's a menu at the view it belongs to.
    func choice<T: Equatable>(_ open: Binding<Bool>, _ title: String, _ options: [Option<T>], chosen: T?, onPick: @escaping (T) -> Void) -> some View {
        modifier(ChoiceSheet(open: open, title: title, options: options, chosen: chosen, onPick: onPick))
    }
}

private struct ChoiceSheet<T: Equatable>: ViewModifier {
    @Binding var open: Bool
    let title: String
    let options: [Option<T>]
    let chosen: T?
    let onPick: (T) -> Void
    @Environment(\.window) private var window

    private func rows(_ pick: @escaping (T) -> Void) -> some View {
        ForEach(options.indices, id: \.self) { i in
            let o = options[i]
            ChoiceItem(o.label, o.detail, selected: o.value == chosen, icon: o.icon) { pick(o.value) }.id(i)
        }
    }

    func body(content: Content) -> some View {
        if window.wide {
            content.popover(isPresented: $open) {
                ScrollViewReader { all in
                    ScrollView {
                        VStack(spacing: 0) {
                            rows {
                                onPick($0)
                                open = false
                            }
                        }
                        .padding(6).frame(minWidth: 260, maxWidth: 400)
                    }
                    .scrollBounceBehavior(.basedOnSize)
                    // Of a long list the part with the current one.
                    .onAppear { if let i = options.firstIndex(where: { $0.value == chosen }) { all.scrollTo(i, anchor: .center) } }
                }
                .modifier(MenuBack()).environment(\.inGroup, false)
            }
        } else {
            content.bottom($open) { leave in
                SheetTitle(title)
                RowGroup {
                    rows { value in
                        onPick(value)
                        leave {}
                    }
                }
                .padding(.horizontal, 12)
            }
        }
    }
}
