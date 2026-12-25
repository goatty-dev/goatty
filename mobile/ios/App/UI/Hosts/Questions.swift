import SwiftUI

/// What a login needs to know, over whatever is on screen.
struct Questions: View {
    let core: Core

    var body: some View {
        if let q = core.questions.first {
            // Each question starts with empty fields.
            QuestionDialog(q: q, to: leads(q)) { accept, fields, remember in
                core.app.answer(question: q.id, accept: accept, fields: fields, remember: remember)
                core.changed(topic: .questions)
            }
            .id(q.id)
        }
    }

    /// It may come from a jump host, and then that's the one to name.
    private func leads(_ q: Question) -> String? {
        let hosts = core.hosts
        guard let host = hosts.first(where: { $0.host.id == q.hostId }) else { return nil }
        let name = hosts.nameOf(host.host)
        return name == q.name ? nil : name
    }
}

struct QuestionDialog: View {
    let q: Question
    /// Where the way through the one that asks leads.
    let to: String?
    let answer: (Bool, [String], Bool) -> Void
    @State private var fields: [String]
    /// Whoever saved the old password wants the new one saved too.
    @State private var keep: Bool
    @FocusState private var at: Int?

    init(q: Question, to: String? = nil, answer: @escaping (Bool, [String], Bool) -> Void) {
        self.q = q
        self.to = to
        self.answer = answer
        var count = 0
        var saved = false
        if case .login(_, _, let asked, _, let savedRefused, _) = q.kind {
            count = asked.count
            saved = savedRefused
        }
        _fields = State(initialValue: Array(repeating: "", count: count))
        _keep = State(initialValue: saved)
    }

    var body: some View {
        switch q.kind {
        case .hostKey(let algorithm, let fingerprint, let knownBefore):
            hostKey(algorithm, fingerprint, knownBefore)
        case .useKey(let key, let fingerprint, let purpose):
            useKey(key, fingerprint, purpose)
        case .login(let title, let instructions, let asked, let retry, let savedRefused, let canRemember):
            login(title, instructions, asked, retry: retry, savedRefused: savedRefused, canRemember: canRemember)
        }
    }

    private var asker: String {
        guard let to else { return q.asker }
        return q.asker + ", on the way to \(to)"
    }

    private func refuse() { answer(false, [], false) }

    private func hostKey(_ algorithm: String, _ fingerprint: String, _ knownBefore: Bool) -> some View {
        let host = q.name
        let rest = algorithm.hasPrefix("ssh-") ? String(algorithm.dropFirst(4)) : algorithm
        let head = String(rest.prefix { $0 != "-" })
        let file = head == "sha2" || head.hasPrefix("ecdsa") ? "ecdsa" : head
        let title = knownBefore ? "\(host) has another key" : "Is this \(host)?"
        let what = knownBefore ? "It now shows a key of another type. Compare it with the one on the host." : "This phone doesn't know its key yet. Compare it with the one on the host."
        return Ask(title, confirm: "Yes, connect", outside: false, onConfirm: { answer(true, [], false) }, onDismiss: { refuse() }) {
            BodyText(asker, goatty.muted.c)
            BodyText(what)
            CodeBlock("\(algorithm)\n\(fingerprint)")
            BodyText("To see it there, run:", goatty.muted.c)
            CodeBlock("ssh-keygen -lf /etc/ssh/ssh_host_\(file)_key.pub")
        }
    }

    private func useKey(_ key: String, _ fingerprint: String, _ purpose: KeyUse) -> some View {
        Ask("Use your key on \(q.name)?", confirm: "Allow once", dismiss: "Refuse", outside: false, onConfirm: { answer(true, [], false) }, onDismiss: { refuse() }) {
            BodyText(wants(purpose), purpose == .unknown ? goatty.warningTone.front : goatty.text.c)
            // The host's own words, set apart from the app's.
            claim(purpose)
            BodyText("With this key:", goatty.muted.c)
            CodeBlock("\(key)\n\(fingerprint)")
            BodyText("The key itself stays on this phone. Refuse it if you didn't just start something that needs it.", goatty.muted.c)
        }
    }

    private func wants(_ purpose: KeyUse) -> String {
        switch purpose {
        case .login: "A program there wants to sign in to another computer. The user it names:"
        case .signature(let namespace):
            namespace == "git" ? "A program there wants to sign a Git commit or tag." : "A program there wants to sign something. What it says it's for:"
        case .unknown: "A program there wants a signature and doesn't say what for."
        }
    }

    @ViewBuilder private func claim(_ purpose: KeyUse) -> some View {
        switch purpose {
        case .login(let user): CodeBlock(blank(user) ? "(none)" : user)
        case .signature(let namespace):
            if namespace != "git" { CodeBlock(blank(namespace) ? "(nothing)" : namespace) }
        case .unknown: EmptyView()
        }
    }

    private func blank(_ text: String) -> Bool { text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    private func signIn() { answer(true, fields, keep) }

    private func login(_ title: String, _ instructions: String, _ asked: [QuestionField], retry: Bool, savedRefused: Bool, canRemember: Bool) -> some View {
        let heading = blank(title) ? "Sign in to \(q.name)" : title
        return Ask(heading, confirm: "Sign in", outside: false, onConfirm: { signIn() }, onDismiss: { refuse() }) {
            BodyText(asker, goatty.muted.c)
            if savedRefused {
                BodyText("The host didn't accept the saved password.", goatty.dangerTone.front)
            } else if retry {
                BodyText("That wasn't right. Try again.", goatty.dangerTone.front)
            }
            if !blank(instructions) { BodyText(instructions) }
            ForEach(asked.indices, id: \.self) { (i: Int) in
                field(i, asked[i], last: i == asked.count - 1)
            }
            if canRemember { Check(text: "Save it, encrypted on this phone", on: $keep) }
        }
    }

    @ViewBuilder private func field(_ i: Int, _ f: QuestionField, last: Bool) -> some View {
        if fields.indices.contains(i) {
            let name = asks(f.text)
            let go: () -> Void = { if last { signIn() } else { at = i + 1 } }
            if f.visible {
                Field($fields[i], name, kind: .code, first: i == 0, onGo: go).focused($at, equals: i)
            } else {
                Secret($fields[i], name, first: i == 0, onGo: go).focused($at, equals: i)
            }
        }
    }

    /// The host's word for a field, without the colon it usually ends with.
    private func asks(_ text: String) -> String {
        var label = text.trimmingCharacters(in: .whitespacesAndNewlines)
        while label.hasSuffix(":") { label.removeLast() }
        return label.isEmpty ? "Answer" : label
    }
}

private struct Check: View {
    let text: String
    @Binding var on: Bool

    var body: some View {
        Toggle(isOn: $on) { Text(text).style(.bodyMedium, goatty.text.c) }
            .tint(goatty.primary.c).frame(minHeight: 44)
    }
}
