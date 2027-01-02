import SwiftUI

/// A text field for whole commands and messages, with everything the phone's
/// keyboard can do. Only sending reaches the terminal.
struct Composer: View {
    let state: AppState
    let term: TerminalState
    let pane: PaneView?
    let enter: Bool

    var body: some View {
        if let pane {
            // Another connection may take over while something is written.
            let host = state.core.hosts.computerOf(pane.hostId)
            Writing(state: state, term: term, pane: pane, host: host, enter: enter).id("\(host) \(pane.session)")
        }
    }

    private struct Writing: View {
        let state: AppState
        let term: TerminalState
        let pane: PaneView
        let host: String
        let enter: Bool
        private let drafts = Drafts()
        @State private var text = ""
        @State private var hidden = false
        @State private var loaded = false

        /// The text was the shell's command line, which has to go when it's sent.
        @State private var replaces = false

        var body: some View {
            let agent = pane.report?.app
            ComposerBox(
                text: $text, hidden: hidden, enter: enter, placeholder: agent.map { "Message to \($0)" } ?? "Type a command", message: agent != nil,
                history: { drafts.history() }, onHide: { hidden.toggle() },
                onEnter: { state.run { [core = state.core] in core.change { $0.composerEnter.toggle() } } },
                onSnippets: { _ = term.onAction("snippets") },
                onClose: {
                    term.composer = false
                    term.view?.showKeyboard()
                }, onSend: send)
            .onAppear {
                guard !loaded else { return }
                loaded = true
                text = drafts.load(host, pane.session)
            }
            .task {
                guard text.isEmpty, let line = await term.askCommandLine(), !line.isEmpty, text.isEmpty else { return }
                text = line
                replaces = true
            }
            .task(id: "\(hidden) \(text)") {
                // A hidden text isn't written anywhere.
                if hidden { return save("") }
                try? await Task.sleep(for: .seconds(0.4))
                if !Task.isCancelled, loaded { save(text) }
            }
            .onDisappear { if !hidden { save(text) } }
        }

        private func save(_ s: String) { drafts.save(host, pane.session, s) }

        private func send() {
            if term.status?.connected == false { return state.say("Not connected. Your text is kept here.") }
            if text.isEmpty, !enter { return }
            if replaces { _ = term.pane?.lineEdit(action: .clear) }
            term.pane?.compose(text: text, enter: enter)
            term.view?.wrote()
            if !hidden { drafts.sent(text) }
            replaces = false
            text = ""
            save("")
        }
    }
}

struct ComposerBox: View {
    @Binding var text: String
    let hidden: Bool
    let enter: Bool
    let placeholder: String
    /// Sentences for a coding agent, not commands.
    var message = false
    var history: () -> [String] = { [] }
    var onHide: () -> Void = {}
    var onEnter: () -> Void = {}
    var onSnippets: () -> Void = {}
    var onClose: () -> Void = {}
    var onSend: () -> Void = {}

    @State private var past: [String] = []
    @State private var open = false
    @State private var height: CGFloat = 24
    @State private var editor = Editor()

    var body: some View {
        VStack(spacing: 0) {
            ZStack(alignment: .topLeading) {
                if text.isEmpty { Text(placeholder).style(.bodyLarge, goatty.faint.c).lineLimit(1).accessibilityHidden(true) }
                Editing(text: $text, height: $height, hidden: hidden, message: message, label: placeholder, editor: editor, onSend: onSend).frame(height: height)
            }
            .padding(.init(top: 12, leading: 14, bottom: 2, trailing: 14))
            HStack(spacing: 0) {
                IconAction(.x, "Close the composer", action: onClose)
                IconAction(.history, "Sent before") {
                    past = history()
                    open = true
                }
                .dropdown($open) {
                    if past.isEmpty { MenuItem("Nothing sent yet", nil, enabled: false) {} }
                    ForEach(past.prefix(20), id: \.self) { t in MenuItem(t.trimmingCharacters(in: .whitespacesAndNewlines), nil, lines: 2) { text = t } }
                }
                IconAction(.braces, "Snippets", action: onSnippets)
                IconAction(.rotateCcw, "Undo", enabled: !hidden && !text.isEmpty) { editor.view?.undoManager?.undo() }
                IconAction(hidden ? .eyeOff : .eye, hidden ? "Show the text" : "Hide the text", tint: hidden ? goatty.accentText.c : goatty.muted.c, action: onHide)
                Spacer(minLength: 0)
                Button(action: onEnter) {
                    Text("Enter").style(.labelLarge, enter ? goatty.accentText.c : goatty.muted.c).padding(.horizontal, 12).frame(height: 32)
                        .background(enter ? goatty.accentSoft.c : .clear, in: .round(Round.small))
                        .overlay { RoundedRectangle(cornerRadius: Round.small, style: .continuous).strokeBorder(enter ? .clear : goatty.border.c) }
                        .frame(height: 44).contentShape(.rect)
                }
                .buttonStyle(.plain).accessibilityLabel("Press Enter after sending").accessibilityAddTraits(enter ? .isSelected : [])
                IconAction(.arrowUp, "Send", tint: goatty.accentText.c, action: onSend)
            }
            .padding(.horizontal, 2)
        }
        .background(goatty.inputBg.c, in: .round(Round.medium)).overlay { RoundedRectangle(cornerRadius: Round.medium, style: .continuous).strokeBorder(goatty.border.c) }
        .padding(.horizontal, 6).padding(.vertical, 4)
    }

    /// The field, for its undo.
    fileprivate final class Editor { weak var view: UITextView? }
}

/// Grows with its text, up to seven lines. A hidden text stands in a field for
/// secrets, which has only one. Both are always there: the keyboard goes from
/// one to the other, and would close and open again if one came after the other.
private struct Editing: UIViewRepresentable {
    @Binding var text: String
    @Binding var height: CGFloat
    let hidden: Bool
    let message: Bool
    let label: String
    let editor: ComposerBox.Editor
    let onSend: () -> Void

    func makeUIView(context: Context) -> Both {
        let both = Both(hidden)
        let v = both.writer
        v.delegate = context.coordinator
        v.backgroundColor = .clear
        v.textContainerInset = .zero
        v.textContainer.lineFragmentPadding = 0
        v.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        v.autocapitalizationType = message ? .sentences : .none
        v.autocorrectionType = message ? .yes : .default
        v.smartQuotesType = .no
        v.smartDashesType = .no
        let secret = both.secret
        secret.delegate = context.coordinator
        secret.addTarget(context.coordinator, action: #selector(Teller.secretChanged), for: .editingChanged)
        secret.isSecureTextEntry = true
        secret.autocapitalizationType = .none
        secret.autocorrectionType = .no
        secret.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        editor.view = v
        return both
    }

    func updateUIView(_ both: Both, context: Context) {
        context.coordinator.parent = self
        let (v, secret) = (both.writer, both.secret)
        v.onSend = onSend
        v.accessibilityLabel = label
        secret.accessibilityLabel = label
        v.font = Style.bodyLarge.uiFont()
        secret.font = v.font
        v.textColor = goatty.text.ui
        secret.textColor = goatty.text.ui
        v.tintColor = goatty.accent.ui
        secret.tintColor = goatty.accent.ui
        if v.text != text {
            v.text = text
            v.selectedRange = NSRange(location: v.text.utf16.count, length: 0)
        }
        // Out of the secure field's hands while it isn't shown.
        let line = hidden ? oneLine(text) : ""
        if secret.text != line { secret.text = line }
        DispatchQueue.main.async {
            both.show(hidden)
            grow(both)
        }
    }

    func grow(_ both: Both) {
        guard both.bounds.width > 0 else { return }
        let v = both.writer
        let wants = hidden ? both.secret.intrinsicContentSize.height : v.sizeThatFits(CGSize(width: both.bounds.width, height: .greatestFiniteMagnitude)).height
        let now = min(max(wants, 24), 170)
        if abs(now - height) > 0.5 { height = now }
    }

    func makeCoordinator() -> Teller { Teller(self) }

    final class Teller: NSObject, UITextViewDelegate, UITextFieldDelegate {
        var parent: Editing
        init(_ parent: Editing) { self.parent = parent }

        func textViewDidChange(_ v: UITextView) {
            parent.text = v.text
            if let both = v.superview as? Both { parent.grow(both) }
        }

        /// The change is made here: by itself a secure field forgets what was in it
        /// with the first key, and has no lines.
        func textField(_ field: UITextField, shouldChangeCharactersIn range: NSRange, replacementString new: String) -> Bool {
            let old = parent.text as NSString
            guard range.location + range.length <= old.length else { return true }
            let now = old.replacingCharacters(in: range, with: new)
            parent.text = now
            field.text = oneLine(now)
            if let at = field.position(from: field.beginningOfDocument, offset: range.location + new.utf16.count) { field.selectedTextRange = field.textRange(from: at, to: at) }
            return false
        }

        /// What came another way, like a filled in password.
        @objc func secretChanged(_ field: UITextField) { if let now = field.text, now != oneLine(parent.text) { parent.text = now } }

        func textFieldShouldReturn(_ field: UITextField) -> Bool {
            parent.onSend()
            return false
        }
    }

    final class Both: UIView {
        let writer = Writer()
        let secret = UITextField()
        private var hidden: Bool

        init(_ hidden: Bool) {
            self.hidden = hidden
            super.init(frame: .zero)
            for v in [writer, secret] {
                v.frame = bounds
                v.autoresizingMask = [.flexibleWidth, .flexibleHeight]
                addSubview(v)
            }
            writer.isHidden = hidden
            secret.isHidden = !hidden
        }
        required init?(coder: NSCoder) { fatalError() }

        func show(_ hidden: Bool) {
            guard hidden != self.hidden else { return }
            self.hidden = hidden
            let (old, new): (UIView, UIView) = hidden ? (writer, secret) : (secret, writer)
            new.isHidden = false
            new.becomeFirstResponder()
            // Only now: a hidden field gives the keyboard up.
            old.isHidden = true
        }

        override func didMoveToWindow() {
            super.didMoveToWindow()
            if window != nil { DispatchQueue.main.async { (self.hidden ? self.secret : self.writer).becomeFirstResponder() } }
        }
    }

    final class Writer: UITextView {
        var onSend: () -> Void = {}
        override var keyCommands: [UIKeyCommand]? {
            [UIKeyModifierFlags.control, .command].map { UIKeyCommand(input: "\r", modifierFlags: $0, action: #selector(send)) }
        }
        @objc private func send() { onSend() }
    }
}

/// As long as `text`, for a field without lines.
private func oneLine(_ text: String) -> String { String(String.UnicodeScalarView(text.unicodeScalars.map { $0 == "\n" || $0 == "\r" ? " " : $0 })) }
