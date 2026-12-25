import SwiftUI

/// What a field is for, which is what the keyboard is like.
enum FieldKind {
    /// Words, with a capital at the start.
    case sentences
    /// Words as they come.
    case plain
    /// Names of things, commands, code: nothing is corrected.
    case code
    case url, number, decimal
    /// Codes in capitals.
    case capitals
}

private extension View {
    func keyboard(_ kind: FieldKind) -> some View {
        let type: UIKeyboardType = switch kind {
        case .sentences, .plain: .default
        case .code, .capitals: .asciiCapable
        case .url: .URL
        case .number: .numberPad
        case .decimal: .decimalPad
        }
        let caps: TextInputAutocapitalization = switch kind {
        case .sentences: .sentences
        case .capitals: .characters
        default: .never
        }
        return keyboardType(type).textInputAutocapitalization(caps).autocorrectionDisabled(kind != .sentences && kind != .plain)
    }
}

/// Nothing one types here is prose: quotes and dashes stay what they are.
/// SwiftUI has no word for it, so every field is told when it's used.
@MainActor func plainFields() {
    for name in [UITextField.textDidBeginEditingNotification, UITextView.textDidBeginEditingNotification] {
        NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { n in
            MainActor.assumeIsolated {
                if let f = n.object as? UITextField, f.smartQuotesType != .no {
                    (f.smartQuotesType, f.smartDashesType, f.smartInsertDeleteType) = (.no, .no, .no)
                    f.reloadInputViews()
                } else if let f = n.object as? UITextView, f.smartQuotesType != .no {
                    (f.smartQuotesType, f.smartDashesType, f.smartInsertDeleteType) = (.no, .no, .no)
                    f.reloadInputViews()
                }
            }
        }
    }
}

/// The field one types in, wherever it is.
@MainActor func fieldInUse() -> (UIView & UITextInput)? { FirstResponder.find() }

/// Puts the keyboard away.
@MainActor func hideKeyboard() { UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil) }

@MainActor private enum FirstResponder {
    weak static var found: UIResponder?
    static func find() -> (UIView & UITextInput)? {
        found = nil
        UIApplication.shared.sendAction(#selector(UIResponder.tellIfFirst), to: nil, from: nil, for: nil)
        return found as? (UIView & UITextInput)
    }
}

extension UIResponder {
    @objc fileprivate func tellIfFirst() { FirstResponder.found = self }
}

/// Keys above the keyboard that type into the command being written. There's
/// one in the environment of pages that have them; `Field`s with `mono` tell
/// it when they're in use.
@MainActor @Observable
final class Signs {
    fileprivate var users = Set<UUID>()
    var shown: Bool { !users.isEmpty }

    /// Puts `text` at the cursor, which ends up `back` characters before its end.
    func type(_ text: String, back: Int = 0) {
        guard let field = fieldInUse() else { return }
        field.insertText(text)
        if back > 0, let at = field.selectedTextRange?.start, let to = field.position(from: at, offset: -back) {
            field.selectedTextRange = field.textRange(from: to, to: to)
        }
    }
}

private struct SignsKey: EnvironmentKey { static let defaultValue: Signs? = nil }
extension EnvironmentValues {
    var signs: Signs? {
        get { self[SignsKey.self] }
        set { self[SignsKey.self] = newValue }
    }
}

/// What's around a field: its label over it, and a hint or an error below.
private struct FieldFrame<Content: View>: View {
    let label: String
    let hint: String?
    let error: String?
    let focused: Bool
    @ViewBuilder let content: Content
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(label).style(.labelLarge, error != nil ? goatty.dangerTone.front : focused ? goatty.accentText.c : goatty.muted.c).padding(.leading, 4).accessibilityHidden(true)
            content.padding(.leading, 14).frame(minHeight: 50).plate(goatty.inputBg.c)
                .overlay { RoundedRectangle(cornerRadius: Round.medium, style: .continuous).strokeBorder(error != nil ? goatty.danger.c : focused ? goatty.accent.c : goatty.border.c, lineWidth: focused ? 2 : 1) }
            if let below = error ?? hint {
                Text(below).style(.bodySmall, error != nil ? goatty.dangerTone.front : goatty.muted.c).padding(.leading, 4).fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

/// A line, or several, to type in.
///
///     Field($name, "Name", placeholder: "My server")
struct Field: View {
    @Binding var value: String
    let label: String
    var placeholder: String?
    var hint: String?
    var error: String?
    var kind: FieldKind
    var lines: Int
    var mono: Bool
    /// It has the keyboard as soon as it's there.
    var first: Bool
    /// What the keyboard's own button does. Without it the button only puts the keyboard away.
    var onGo: (() -> Void)?
    private var trailing: AnyView?
    @FocusState private var focused: Bool
    @Environment(\.signs) private var signs
    @State private var id = UUID()

    init(_ value: Binding<String>, _ label: String, placeholder: String? = nil, hint: String? = nil, error: String? = nil, kind: FieldKind? = nil, lines: Int = 1, mono: Bool = false, first: Bool = false, onGo: (() -> Void)? = nil) {
        _value = value
        self.label = label
        self.placeholder = placeholder
        self.hint = hint
        self.error = error
        self.kind = kind ?? (mono ? .code : .plain)
        self.lines = lines
        self.mono = mono
        self.first = first
        self.onGo = onGo
    }

    /// An `IconAction` at its end.
    func trailing(@ViewBuilder _ v: () -> some View) -> Field {
        var new = self
        new.trailing = AnyView(v())
        return new
    }

    var body: some View {
        FieldFrame(label: label, hint: hint, error: error, focused: focused) {
            HStack(spacing: 0) {
                TextField("", text: $value, prompt: placeholder.map { Text($0).foregroundStyle(goatty.faint.c) }, axis: lines > 1 ? .vertical : .horizontal)
                    .lineLimit(lines > 1 ? lines...(lines + 6) : 1...1)
                    .style(.bodyLarge, goatty.text.c, mono: mono).tint(goatty.accent.c).keyboard(kind).submitLabel(onGo != nil ? .go : lines > 1 ? .return : .done)
                    .focused($focused).onSubmit { onGo?() }.padding(.vertical, 12).accessibilityLabel(label).accessibilityHint(error ?? hint ?? "")
                if let trailing { trailing } else { Spacer().frame(width: 14) }
            }
        }
        .contentShape(.rect).onTapGesture { focused = true }
        .onAppear { if first { DispatchQueue.main.asyncAfter(deadline: .now() + 0.35) { focused = true } } }
        .onChange(of: focused) { if mono { if focused { signs?.users.insert(id) } else { signs?.users.remove(id) } } }
        .onDisappear { signs?.users.remove(id) }
    }
}

/// For passwords, which can be looked at on request.
struct Secret: View {
    @Binding var value: String
    let label: String
    var hint: String?
    var error: String?
    var first: Bool
    var onGo: (() -> Void)?
    @State private var show = false
    @FocusState private var focus: Bool?

    init(_ value: Binding<String>, _ label: String, hint: String? = nil, error: String? = nil, first: Bool = false, onGo: (() -> Void)? = nil) {
        _value = value
        self.label = label
        self.hint = hint
        self.error = error
        self.first = first
        self.onGo = onGo
    }

    var body: some View {
        FieldFrame(label: label, hint: hint, error: error, focused: focus != nil) {
            HStack(spacing: 0) {
                ZStack {
                    if show { TextField("", text: $value).focused($focus, equals: true) } else { SecureField("", text: $value).focused($focus, equals: false) }
                }
                .style(.bodyLarge, goatty.text.c).tint(goatty.accent.c).textContentType(.password).keyboard(.code).submitLabel(onGo != nil ? .go : .done)
                .onSubmit { onGo?() }.accessibilityLabel(label)
                IconAction(show ? .eyeOff : .eye, show ? "Hide it" : "Show it") {
                    let typing = focus != nil
                    show.toggle()
                    if typing { DispatchQueue.main.async { focus = show } }
                }
            }
        }
        .contentShape(.rect).onTapGesture { focus = show }
        .onAppear { if first { DispatchQueue.main.asyncAfter(deadline: .now() + 0.35) { focus = false } } }
        // A new error means it was wrong: it's asked again.
        .onChange(of: error) { if error != nil { focus = show } }
    }
}

/// Leaves only what fits of a list on the same page.
struct FilterField: View {
    @Binding var query: String
    let hint: String
    var first: Bool
    /// What the keyboard's own button does.
    var onGo: (() -> Void)?
    @FocusState private var focused: Bool

    init(_ query: Binding<String>, _ hint: String, first: Bool = false, onGo: (() -> Void)? = nil) {
        _query = query
        self.hint = hint
        self.first = first
        self.onGo = onGo
    }

    var body: some View {
        HStack(spacing: 10) {
            Glyph(.search, size: 18)
            TextField("", text: $query, prompt: Text(hint).foregroundStyle(goatty.muted.c)).style(.bodyLarge, goatty.text.c).tint(goatty.accent.c).keyboard(.code)
                .submitLabel(.search).focused($focused).onSubmit { onGo?() }.accessibilityLabel(hint)
            if !query.isEmpty { IconAction(.x, "Clear") { query = "" } }
        }
        .padding(.leading, 14).padding(.trailing, 2).frame(minHeight: 48).plate(goatty.inset.c)
        .contentShape(.rect).onTapGesture { focused = true }
        .onAppear { if first { DispatchQueue.main.async { focused = true } } }
    }
}
