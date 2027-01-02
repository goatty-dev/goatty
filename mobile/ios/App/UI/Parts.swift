import SwiftUI

struct Glyph: View {
    let icon: Icon
    var label: String?
    var size: CGFloat
    var tint: Color?

    /// `tint` is `goatty.muted.c` unless something else is given.
    init(_ icon: Icon, _ label: String? = nil, size: CGFloat = 20, tint: Color? = nil) {
        self.icon = icon
        self.label = label
        self.size = size
        self.tint = tint
    }

    var body: some View {
        Image(icon.rawValue).resizable().scaledToFit().frame(width: size, height: size).foregroundStyle(tint ?? goatty.muted.c)
            .accessibilityLabel(label ?? "").accessibilityHidden(label == nil)
    }
}

/// A button that's only an icon. `label` says what it does to those who don't see it.
struct IconAction: View {
    let icon: Icon
    let label: String
    var tint: Color?
    var enabled = true
    let action: () -> Void

    init(_ icon: Icon, _ label: String, tint: Color? = nil, enabled: Bool = true, action: @escaping () -> Void) {
        self.icon = icon
        self.label = label
        self.tint = tint
        self.enabled = enabled
        self.action = action
    }

    var body: some View {
        Button(action: action) {
            Glyph(icon, size: 22, tint: enabled ? tint : goatty.faint.c).frame(width: 44, height: 44).contentShape(.rect)
        }
        .buttonStyle(Pressed(radius: 22)).disabled(!enabled).accessibilityLabel(label).hoverEffect(.highlight)
    }
}

/// Darker, or lighter, while a finger is on it.
struct Pressed: ButtonStyle {
    var radius: CGFloat = 0
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.background(goatty.text.c.opacity(configuration.isPressed ? 0.09 : 0), in: .round(radius))
    }
}

// ---- pages ----

/// The space between a page's edge and what's on it.
let EDGE: CGFloat = 16
/// How wide a page gets.
let PAGE: CGFloat = 640

/// A screen with a title, scrolling as a whole. `big`: one of the places in
/// the navigation bar, with a large title or a `brand` instead of a way back.
///
///     Page("Hosts", big: true) { … }
///         .actions { IconAction(.plus, "Add") { … } }
///         .bottom { PrimaryButton("Save", .check, wide: true) { … } }
///
/// What's in it stands under each other with a gap of 12. With `scroll` off,
/// it gets the page's height and scrolls by itself, if at all.
struct Page<Content: View>: View {
    @Environment(\.beside) private var beside
    @Environment(\.window) private var window
    private let title: String
    private let onBack: (() -> Void)?
    private let big: Bool
    private let scroll: Bool
    private let content: Content
    private var sign: AnyView?
    private var brand: AnyView?
    private var actions: AnyView?
    private var bottom: AnyView?
    private var top: AnyView?
    private var broad = false

    init(_ title: String, onBack: (() -> Void)? = nil, big: Bool = false, scroll: Bool = true, @ViewBuilder content: () -> Content) {
        self.title = title
        self.onBack = onBack
        self.big = big
        self.scroll = scroll
        self.content = content()
    }

    private func with(_ change: (inout Page) -> Void) -> Page {
        var new = self
        change(&new)
        return new
    }

    /// Goes before the title.
    func sign(@ViewBuilder _ v: () -> some View) -> Page { with { $0.sign = AnyView(v()) } }
    /// In place of the title.
    func brand(@ViewBuilder _ v: () -> some View) -> Page { with { $0.brand = AnyView(v()) } }
    /// `IconAction`s at the end of the title's line.
    func actions(@ViewBuilder _ v: () -> some View) -> Page { with { $0.actions = AnyView(HStack(spacing: 0, content: v)) } }
    /// Stays in place below what scrolls: the page's one `PrimaryButton`.
    func bottom(_ on: Bool = true, @ViewBuilder _ v: () -> some View) -> Page { with { $0.bottom = on ? AnyView(VStack(spacing: 8, content: v)) : nil } }
    /// Stays in place above what scrolls.
    func top(_ on: Bool = true, @ViewBuilder _ v: () -> some View) -> Page { with { $0.top = on ? AnyView(v()) : nil } }

    /// It gets as wide as the window: for what has long lines, not for rows and texts.
    func full() -> Page { with { $0.broad = true } }

    private var back: (() -> Void)? { beside ? nil : onBack }

    private var head: some View {
        HStack(spacing: 0) {
            if let back { IconAction(.arrowLeft, "Back", tint: goatty.text.c, action: back) }
            if let brand {
                brand
                Spacer(minLength: 0)
            } else {
                if let sign { sign.padding(.trailing, 8) }
                Text(title).style(big ? .headlineLarge : .titleLarge, goatty.text.c).lineLimit(1).padding(.horizontal, back != nil ? 4 : 0)
                    .frame(maxWidth: .infinity, alignment: .leading).accessibilityAddTraits(.isHeader)
            }
            actions
        }
        .padding(.leading, back != nil ? 4 : EDGE + 4).padding(.trailing, 8).frame(minHeight: big && !window.low ? 68 : 56)
    }

    var body: some View {
        // On a phone on its side the title scrolls away, and what's below the page is beside it.
        let away = window.low && scroll
        VStack(spacing: 0) {
            if !away {
                // The title stands over what it's the title of.
                head.frame(maxWidth: broad ? .infinity : PAGE)
                if let top { top.frame(maxWidth: PAGE - EDGE * 2).padding(.init(top: 4, leading: EDGE, bottom: 8, trailing: EDGE)) }
            }
            HStack(spacing: 0) {
                let rows = VStack(alignment: .leading, spacing: 12) {
                    if away, let top { top }
                    content
                }
                .frame(maxWidth: .infinity, maxHeight: scroll ? nil : .infinity, alignment: .topLeading)
                .padding(.horizontal, EDGE)
                let wide: CGFloat = broad ? .infinity : window.low && bottom == nil ? 900 : PAGE
                if scroll {
                    ScrollView {
                        VStack(spacing: 0) {
                            if away { head }
                            rows
                        }
                        .frame(maxWidth: wide).padding(.bottom, 20).frame(maxWidth: .infinity)
                    }
                    .scrollDismissesKeyboard(.interactively)
                } else {
                    rows.frame(maxWidth: wide).frame(maxWidth: .infinity)
                }
                if window.low, let bottom {
                    bottom.frame(width: 244).padding(.trailing, EDGE).padding(.vertical, 10).frame(maxHeight: .infinity, alignment: .bottom)
                }
            }
            if !window.low, let bottom {
                bottom.frame(maxWidth: PAGE - EDGE * 2).padding(.horizontal, EDGE).padding(.vertical, 10)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(goatty.bg.c.ignoresSafeArea())
    }
}

/// What the group below it is about, maybe with a button for the group on the same line.
struct SectionTitle<Actions: View>: View {
    let text: String
    let actions: Actions

    init(_ text: String, @ViewBuilder actions: () -> Actions) {
        self.text = text
        self.actions = actions()
    }

    var body: some View {
        HStack(spacing: 0) {
            Text(text).style(.titleSmall, goatty.muted.c).accessibilityAddTraits(.isHeader)
            Spacer(minLength: 8)
            actions
        }
        .padding(.leading, 4).padding(.top, Actions.self == EmptyView.self ? 14 : 4).frame(minHeight: Actions.self == EmptyView.self ? 0 : 40)
    }
}

extension SectionTitle where Actions == EmptyView {
    init(_ text: String) { self.init(text) { EmptyView() } }
}

// ---- groups of rows ----

/// Rows that belong together. A small gap separates them, the same between all
/// of them, so nobody has to think of lines.
struct RowGroup<Content: View>: View {
    @ViewBuilder let content: Content
    var body: some View {
        VStack(spacing: 2) { content }.frame(maxWidth: .infinity).clipShape(.round(Round.large)).environment(\.inGroup, true)
    }
}

/// One row of a group whose other rows are drawn on their own, as in a long `LazyVStack(spacing: 2)`.
struct RowGroupPart<Content: View>: View {
    let first: Bool
    let last: Bool
    /// It has a line around it.
    var chosen = false
    @ViewBuilder let content: Content
    var body: some View {
        let shape = UnevenRoundedRectangle(topLeadingRadius: first ? 18 : 4, bottomLeadingRadius: last ? 18 : 4, bottomTrailingRadius: last ? 18 : 4, topTrailingRadius: first ? 18 : 4, style: .continuous)
        content.frame(maxWidth: .infinity)
            .clipShape(shape)
            .overlay { if chosen { shape.strokeBorder(goatty.accent.c, lineWidth: 1.5).allowsHitTesting(false) } }
            .environment(\.inGroup, true)
    }
}

extension View {
    /// The background of a row in a `RowGroup`.
    func tile(on: Bool = false, pressed: Bool = false) -> some View { modifier(Tile(on: on, pressed: pressed)) }
}

private struct Tile: ViewModifier {
    @Environment(\.inGroup) private var inGroup
    let on: Bool
    let pressed: Bool
    func body(content: Content) -> some View {
        content.background {
            ZStack {
                if inGroup { RoundedRectangle(cornerRadius: 4).fill(on ? over(goatty.accentSoft, goatty.card).c : goatty.card.c) }
                if pressed { RoundedRectangle(cornerRadius: inGroup ? 4 : Round.medium).fill(goatty.text.c.opacity(0.07)) }
            }
        }
    }
}

/// An icon on a small plate, which gives a list of places a firm left edge.
struct IconTile: View {
    let icon: Icon
    var tint: Color?
    var size: CGFloat
    var back: Color?
    var badge: Color?

    init(_ icon: Icon, tint: Color? = nil, size: CGFloat = 38, back: Color? = nil, badge: Color? = nil) {
        self.icon = icon
        self.tint = tint
        self.size = size
        self.back = back
        self.badge = badge
    }

    var body: some View {
        Glyph(icon, size: size * 0.5, tint: tint ?? goatty.text.c).frame(width: size, height: size).plate(back ?? goatty.control.c, size * 0.3).badged(badge)
    }
}

extension View {
    /// A dot at the corner of a plate, cut out of it, so it reads on any color.
    @ViewBuilder func badged(_ color: Color?) -> some View {
        if let color {
            overlay(alignment: .bottomTrailing) { Dot(color).padding(2).background(goatty.card.c, in: .circle).offset(x: 3, y: 3) }
        } else {
            self
        }
    }
}

/// The part of a row that takes the finger: all of it, behind what's on it.
/// Buttons in a row lie over it.
private struct RowTap: ViewModifier {
    var on = false
    var label: String
    var value: String?
    let onClick: (() -> Void)?
    var onLongClick: (() -> Void)?
    @State private var pressed = false

    func body(content: Content) -> some View {
        content.background {
            if onClick != nil || onLongClick != nil {
                Color.clear.tile(on: on, pressed: pressed).contentShape(.rect)
                    .onTapGesture { onClick?() }
                    .onLongPressGesture(minimumDuration: onLongClick == nil ? 60 : 0.4, maximumDistance: 10) {
                        guard let onLongClick else { return }
                        UIImpactFeedbackGenerator(style: .medium).impactOccurred()
                        onLongClick()
                    } onPressingChanged: { pressed = $0 }
                    .hoverEffect(.highlight)
                    .accessibilityElement().accessibilityLabel(label).accessibilityValue(value ?? "")
                    .accessibilityAddTraits(on ? [.isButton, .isSelected] : .isButton).accessibilityAction { onClick?() }
                    .accessibilityActions { if let onLongClick { Button("More", action: onLongClick) } }
            } else {
                Color.clear.tile(on: on)
            }
        }
    }
}

/// A row that says something and maybe leads somewhere.
///
///     Item("Font", "JetBrains Mono", icon: .caseSensitive) { state.go(.fonts) }
///         .trailing { Leads() }
struct Item: View {
    private let title: String
    private let detail: String?
    private let icon: Icon?
    private let iconTint: Color?
    private let titleColor: Color?
    private let titleLines: Int
    private let detailLines: Int
    private let on: Bool
    private let onLongClick: (() -> Void)?
    private let onClick: (() -> Void)?
    private var leading: AnyView?
    private var below: AnyView?
    private var trailing: AnyView?
    private var controls: AnyView?

    /// `on`: the one in use, of several. `detailLines` 1 leaves out the middle.
    init(_ title: String, _ detail: String? = nil, icon: Icon? = nil, iconTint: Color? = nil, titleColor: Color? = nil, titleLines: Int = 3, detailLines: Int = 3, on: Bool = false, onLongClick: (() -> Void)? = nil, onClick: (() -> Void)? = nil) {
        self.title = title
        self.detail = detail
        self.icon = icon
        self.iconTint = iconTint
        self.titleColor = titleColor
        self.titleLines = titleLines
        self.detailLines = detailLines
        self.on = on
        self.onLongClick = onLongClick
        self.onClick = onClick
    }

    private func with(_ change: (inout Item) -> Void) -> Item {
        var new = self
        change(&new)
        return new
    }

    /// In place of the icon.
    func leading(@ViewBuilder _ v: () -> some View) -> Item { with { $0.leading = AnyView(v()) } }
    /// In place of the detail.
    func below(@ViewBuilder _ v: () -> some View) -> Item { with { $0.below = AnyView(v()) } }
    /// At the end, only to look at: a finger there means the row.
    func trailing(@ViewBuilder _ v: () -> some View) -> Item { with { $0.trailing = AnyView(HStack(spacing: 4, content: v)) } }
    /// At the end, with buttons of its own.
    func controls(@ViewBuilder _ v: () -> some View) -> Item { with { $0.controls = AnyView(HStack(spacing: 4, content: v)) } }

    var body: some View {
        let taps = onClick != nil || onLongClick != nil
        HStack(spacing: 16) {
            HStack(spacing: 16) {
                if let leading { leading } else if let icon { Glyph(icon, tint: iconTint) }
                VStack(alignment: .leading, spacing: 3) {
                    Text(title).style(.bodyLarge, titleColor ?? goatty.text.c).lineLimit(titleLines)
                    if let below { below } else if let detail, !detail.isEmpty {
                        Text(detail).style(.bodyMedium, goatty.muted.c).lineLimit(detailLines).truncationMode(detailLines == 1 ? .middle : .tail)
                    }
                }
                .multilineTextAlignment(.leading).frame(maxWidth: .infinity, alignment: .leading)
                if let trailing { trailing }
            }
            // The tap is the background's, and so is what's read aloud.
            .allowsHitTesting(false).accessibilityHidden(taps && below == nil)
            if let controls { controls }
        }
        .padding(.leading, 16).padding(.trailing, trailing != nil || controls != nil ? 10 : 16).padding(.vertical, 10).frame(minHeight: 60)
        .modifier(RowTap(on: on, label: title, value: detail, onClick: onClick, onLongClick: onLongClick))
    }
}

/// Says that a row opens a page of its own.
struct Leads: View {
    var body: some View { Glyph(.chevronRight, size: 18, tint: goatty.faint.c).padding(.trailing, 6) }
}

struct SwitchItem: View {
    let title: String
    var detail: String?
    let on: Bool
    var icon: Icon?
    var enabled: Bool
    let onChange: (Bool) -> Void

    init(_ title: String, _ detail: String? = nil, on: Bool, icon: Icon? = nil, enabled: Bool = true, onChange: @escaping (Bool) -> Void) {
        self.title = title
        self.detail = detail
        self.on = on
        self.icon = icon
        self.enabled = enabled
        self.onChange = onChange
    }

    var body: some View {
        HStack(spacing: 16) {
            if let icon { Glyph(icon) }
            VStack(alignment: .leading, spacing: 3) {
                Text(title).style(.bodyLarge, enabled ? goatty.text.c : goatty.muted.c)
                if let detail { Text(detail).style(.bodyMedium, goatty.muted.c) }
            }
            .multilineTextAlignment(.leading).frame(maxWidth: .infinity, alignment: .leading)
            Flip(on: on)
        }
        .allowsHitTesting(false).padding(.horizontal, 16).padding(.vertical, 10).frame(minHeight: 60)
        .modifier(RowTap(label: title, onClick: enabled ? { onChange(!on) } : nil))
        .accessibilityRepresentation {
            Toggle(isOn: Binding(get: { on }, set: onChange)) {
                Text(title)
                if let detail { Text(detail) }
            }
            .disabled(!enabled)
        }
    }
}

/// A switch. In a row that is one itself (`SwitchItem`) it only shows how things are.
struct Flip: View {
    let on: Bool
    var enabled = true
    var onChange: ((Bool) -> Void)?
    var body: some View {
        Toggle("", isOn: Binding(get: { on }, set: { onChange?($0) })).labelsHidden().tint(goatty.primary.c).disabled(!enabled)
    }
}

/// One of several choices; the current one has the accent and a check.
struct ChoiceItem: View {
    @Environment(\.inGroup) private var inGroup
    let title: String
    var detail: String?
    let selected: Bool
    var icon: Icon?
    let onClick: () -> Void

    init(_ title: String, _ detail: String? = nil, selected: Bool, icon: Icon? = nil, onClick: @escaping () -> Void) {
        self.title = title
        self.detail = detail
        self.selected = selected
        self.icon = icon
        self.onClick = onClick
    }

    var body: some View {
        HStack(spacing: 16) {
            if let icon { Glyph(icon, tint: selected ? goatty.accentText.c : goatty.muted.c) }
            VStack(alignment: .leading, spacing: 2) {
                Text(title).style(.bodyLarge, selected ? goatty.accentText.c : goatty.text.c)
                if let detail { Text(detail).style(.bodyMedium, goatty.muted.c) }
            }
            .multilineTextAlignment(.leading).frame(maxWidth: .infinity, alignment: .leading)
            // Its place stays, or the text would move with the choice.
            Glyph(.check, size: 20, tint: goatty.accentText.c).opacity(selected ? 1 : 0)
        }
        .allowsHitTesting(false).accessibilityHidden(true)
        .padding(.horizontal, inGroup ? 16 : 12).padding(.vertical, 10).frame(minHeight: 56)
        .modifier(RowTap(label: title, value: [selected ? "Selected" : nil, detail].compactMap { $0 }.joined(separator: ", "), onClick: onClick))
    }
}

/// A few short choices next to each other.
struct Segments<T: Equatable>: View {
    let choices: [(T, String)]
    let chosen: T
    var icons: [Icon]?
    let onPick: (T) -> Void

    init(_ choices: [(T, String)], chosen: T, icons: [Icon]? = nil, onPick: @escaping (T) -> Void) {
        self.choices = choices
        self.chosen = chosen
        self.icons = icons
        self.onPick = onPick
    }

    var body: some View {
        HStack(spacing: 4) {
            ForEach(choices.indices, id: \.self) { i in
                let on = choices[i].0 == chosen
                let color = on ? goatty.accentText.c : goatty.muted.c
                Button { onPick(choices[i].0) } label: {
                    HStack(spacing: 8) {
                        if let icons, icons.indices.contains(i) { Glyph(icons[i], size: 17, tint: color) }
                        Text(choices[i].1).style(.labelLarge, color).lineLimit(1).minimumScaleFactor(0.8)
                    }
                    .padding(.horizontal, 6).frame(maxWidth: .infinity, minHeight: 40).plate(on ? goatty.accentSoft.c : .clear, Round.small).contentShape(.rect)
                }
                .buttonStyle(Pressed(radius: Round.small)).accessibilityAddTraits(on ? .isSelected : [])
            }
        }
        .padding(4).plate(goatty.control.c)
    }
}

/// A number between two buttons.
struct NumberStepper: View {
    let shown: String
    let less: String
    let more: String
    let onLess: () -> Void
    let onMore: () -> Void
    var body: some View {
        HStack(spacing: 0) {
            IconAction(.minus, less, tint: goatty.text.c, action: onLess)
            Text(shown).style(.titleMedium, goatty.text.c).frame(minWidth: 36)
            IconAction(.plus, more, tint: goatty.text.c, action: onMore)
        }
        .plate(goatty.control.c)
    }
}

// ---- short facts ----

/// A word or two about a state, in its color.
struct Pill: View {
    let text: String
    var tone: Tone?
    var icon: Icon?
    var dot: Color?

    init(_ text: String, _ tone: Tone? = nil, icon: Icon? = nil, dot: Color? = nil) {
        self.text = text
        self.tone = tone
        self.icon = icon
        self.dot = dot
    }

    var body: some View {
        let tone = tone ?? goatty.neutralTone
        HStack(spacing: 6) {
            if let dot { Dot(dot, size: 7) }
            if let icon { Glyph(icon, size: 13, tint: tone.front) }
            Text(text).style(.labelMedium, tone.front).lineLimit(1).fixedSize()
        }
        .padding(.horizontal, 10).padding(.vertical, 3).frame(minHeight: 26).background(tone.back, in: .capsule)
    }
}

/// Where something is: an icon for what kind of place, and its name. `whole`:
/// others make room for it. `path`: its end says the most.
struct Fact: View {
    let icon: Icon
    let text: String
    var whole: Bool
    var tint: Color?
    var path: Bool
    var most: CGFloat?

    init(_ icon: Icon, _ text: String, whole: Bool = false, tint: Color? = nil, path: Bool = false, most: CGFloat? = nil) {
        self.icon = icon
        self.text = text
        self.whole = whole
        self.tint = tint
        self.path = path
        self.most = most
    }

    var body: some View {
        HStack(spacing: 5) {
            Glyph(icon, size: 13, tint: tint ?? goatty.faint.c)
            Text(text).style(.bodyMedium, goatty.muted.c).lineLimit(1).truncationMode(path ? .head : .tail)
        }
        .frame(maxWidth: most, alignment: .leading).fixedSize(horizontal: whole && most == nil, vertical: false).layoutPriority(whole ? 1 : 0)
    }
}

/// `Fact`s next to each other.
struct Facts<Content: View>: View {
    @ViewBuilder let content: Content
    var body: some View { HStack(spacing: 12) { content } }
}

// ---- buttons ----

private struct Filled: ButtonStyle {
    @Environment(\.isEnabled) private var enabled
    let back: Color
    let front: Color
    var wide: Bool
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.foregroundStyle(enabled ? front : goatty.muted.c)
            .padding(.horizontal, 18).frame(maxWidth: wide ? .infinity : nil, minHeight: 50)
            // What a button stands on that does nothing now: half as much as others.
            .background(enabled ? back : goatty.control.c.opacity(0.5), in: .round(Round.medium))
            .overlay(goatty.text.c.opacity(configuration.isPressed ? 0.1 : 0), in: .round(Round.medium)).contentShape(.round(Round.medium)).hoverEffect(.highlight)
    }
}

private struct ButtonLabel: View {
    let text: String
    let icon: Icon?
    let busy: Bool
    let tint: Color
    var body: some View {
        HStack(spacing: 10) {
            if busy { Spinner(color: tint) } else if let icon { Glyph(icon, size: 18, tint: tint) }
            Text(text).font(Style.labelLarge.font).foregroundStyle(tint).lineLimit(1).minimumScaleFactor(0.8)
        }
    }
}

/// What the page is for. There's one on it. `wide`: as wide as there's room.
struct PrimaryButton: View {
    let text: String
    let icon: Icon?
    var wide: Bool
    var enabled: Bool
    var busy: Bool
    let action: () -> Void

    init(_ text: String, _ icon: Icon?, wide: Bool = false, enabled: Bool = true, busy: Bool = false, action: @escaping () -> Void) {
        self.text = text
        self.icon = icon
        self.wide = wide
        self.enabled = enabled
        self.busy = busy
        self.action = action
    }

    var body: some View {
        let on = enabled && !busy
        Button(action: action) { ButtonLabel(text: text, icon: icon, busy: busy, tint: on ? goatty.onPrimary.c : goatty.muted.c) }
            .buttonStyle(Filled(back: goatty.primary.c, front: goatty.onPrimary.c, wide: wide)).disabled(!on)
    }
}

/// Every other button.
struct QuietButton: View {
    let text: String
    let icon: Icon?
    var wide: Bool
    var danger: Bool
    var enabled: Bool
    var busy: Bool
    let action: () -> Void

    init(_ text: String, _ icon: Icon?, wide: Bool = false, danger: Bool = false, enabled: Bool = true, busy: Bool = false, action: @escaping () -> Void) {
        self.text = text
        self.icon = icon
        self.wide = wide
        self.danger = danger
        self.enabled = enabled
        self.busy = busy
        self.action = action
    }

    var body: some View {
        let on = enabled && !busy
        let front = danger ? goatty.dangerTone.front : goatty.text.c
        Button(action: action) { ButtonLabel(text: text, icon: icon, busy: busy, tint: on ? front : goatty.muted.c) }
            .buttonStyle(Filled(back: goatty.control.c, front: front, wide: wide)).disabled(!on)
    }
}

/// Only words, for something on the side.
struct TextAction: View {
    let text: String
    var color: Color?
    var enabled: Bool
    let action: () -> Void

    init(_ text: String, color: Color? = nil, enabled: Bool = true, action: @escaping () -> Void) {
        self.text = text
        self.color = color
        self.enabled = enabled
        self.action = action
    }

    var body: some View {
        Button(action: action) {
            Text(text).style(.labelLarge, enabled ? color ?? goatty.accentText.c : goatty.faint.c).padding(.horizontal, 12).frame(minHeight: 44).contentShape(.rect)
        }
        .buttonStyle(Pressed(radius: Round.medium)).disabled(!enabled)
    }
}

/// Something to know, and what can be done about it: buttons in `actions`.
/// Only trouble gets a color of its own.
struct NoticeCard<Actions: View>: View {
    let tone: Tone
    let title: String
    let text: String?
    let icon: Icon
    let actions: Actions

    init(_ tone: Tone, _ title: String, _ text: String? = nil, icon: Icon, @ViewBuilder actions: () -> Actions) {
        self.tone = tone
        self.title = title
        self.text = text
        self.icon = icon
        self.actions = actions()
    }

    var body: some View {
        let calm = tone == goatty.accentTone
        VStack(alignment: .leading, spacing: 14) {
            HStack(alignment: .top, spacing: 14) {
                if calm { IconTile(icon, tint: tone.front, back: tone.back) } else { Glyph(icon, size: 22, tint: tone.front) }
                VStack(alignment: .leading, spacing: 3) {
                    Text(title).style(.titleMedium, calm ? goatty.text.c : tone.front)
                    if let text, !text.isEmpty { Text(text).style(.bodyMedium, calm ? goatty.muted.c : goatty.text.c) }
                }
                .frame(maxWidth: .infinity, minHeight: calm ? 38 : 0, alignment: .leading)
            }
            .accessibilityElement(children: .combine)
            if Actions.self != EmptyView.self { HStack(spacing: 8) { actions } }
        }
        .padding(16).frame(maxWidth: .infinity, alignment: .leading).plate(calm ? goatty.card.c : tone.back, Round.large)
    }
}

extension NoticeCard where Actions == EmptyView {
    init(_ tone: Tone, _ title: String, _ text: String? = nil, icon: Icon) { self.init(tone, title, text, icon: icon) { EmptyView() } }
}

/// Nothing here yet.
struct EmptyNote<Action: View>: View {
    let icon: Icon
    let title: String
    let text: String?
    let action: Action

    init(_ icon: Icon, _ title: String, _ text: String? = nil, @ViewBuilder action: () -> Action) {
        self.icon = icon
        self.title = title
        self.text = text
        self.action = action()
    }

    var body: some View {
        VStack(spacing: 8) {
            IconTile(icon, tint: goatty.muted.c, size: 60).padding(.bottom, 6)
            Text(title).style(.titleMedium, goatty.text.c)
            if let text { Text(text).style(.bodyMedium, goatty.muted.c) }
            if Action.self != EmptyView.self { action.padding(.top, 8) }
        }
        .multilineTextAlignment(.center).padding(.vertical, 36).padding(.horizontal, 12).frame(maxWidth: .infinity)
    }
}

extension EmptyNote where Action == EmptyView {
    init(_ icon: Icon, _ title: String, _ text: String? = nil) { self.init(icon, title, text) { EmptyView() } }
}

struct Dot: View {
    let color: Color
    let size: CGFloat
    init(_ color: Color, size: CGFloat = 9) {
        self.color = color
        self.size = size
    }
    var body: some View { Circle().fill(color).frame(width: size, height: size) }
}

struct Spinner: View {
    let size: CGFloat
    let color: Color?
    @State private var turning = false
    init(size: CGFloat = 18, color: Color? = nil) {
        self.size = size
        self.color = color
    }
    var body: some View {
        Circle().trim(from: 0, to: 0.72).stroke(color ?? goatty.accent.c, style: .init(lineWidth: 2, lineCap: .round)).padding(1).frame(width: size, height: size)
            .rotationEffect(.degrees(turning ? 360 : 0)).animation(.linear(duration: 0.9).repeatForever(autoreverses: false), value: turning)
            .onAppear { turning = true }.accessibilityLabel("Working")
    }
}

struct BodyText: View {
    let text: String
    let color: Color?
    let align: TextAlignment?
    /// `align`: over the whole width.
    init(_ text: String, _ color: Color? = nil, align: TextAlignment? = nil) {
        self.text = text
        self.color = color
        self.align = align
    }
    var body: some View {
        Text(text).style(.bodyMedium, color ?? goatty.text.c).multilineTextAlignment(align ?? .leading)
            .frame(maxWidth: align == nil ? nil : .infinity, alignment: align == .center ? .center : .leading).fixedSize(horizontal: false, vertical: true)
    }
}

/// Something to type or compare, which can be selected.
struct CodeBlock: View {
    let text: String
    init(_ text: String) { self.text = text }
    var body: some View {
        // Character by character: ligatures would hide what is really there.
        Text(verbatim: text).style(.bodyMedium, goatty.text.c, mono: true).kerning(0.01).textSelection(.enabled)
            .padding(12).frame(maxWidth: .infinity, alignment: .leading).plate(goatty.inset.c, Round.small)
    }
}
