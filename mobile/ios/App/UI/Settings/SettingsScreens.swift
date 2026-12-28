import LocalAuthentication
import SwiftUI

@MainActor
struct SettingsScreen: View {
    let state: AppState
    @Environment(\.onTop) private var onTop
    @State private var entries: [Entry] = []

    init(state: AppState) { self.state = state }

    /// From a terminal it's a page like any other, with a way back.
    private var back: (() -> Void)? {
        if state.stack.first == .settings { return nil }
        return { state.back() }
    }

    /// What the plugins have is found too.
    private var setup: HostSetup? { state.setupHost.flatMap { state.core.setups[$0] } }

    var body: some View {
        SettingsHub(onBack: back, all: entries, sync: state.core.sync.news()) { state.go($0) }
            .watching(state.core, .sync)
            .task(id: state.setupHost) {
                guard let host = state.setupHost else { return }
                state.run({ [core = state.core] in core.app.loadSetup(host: host) })
            }
            // "This host only" is for one visit. Later nobody remembers it was chosen.
            .onChange(of: onTop, initial: true) { if onTop { forgetOnlyHere() } }
            .onChange(of: setup?.plugins, initial: true) { entries = settingEntries(state, setup: setup) }
    }

    private func forgetOnlyHere() {
        for s in state.core.setups.values where s.reach == .here {
            let host = s.hostId
            state.edit({ [core = state.core] in try core.app.setOnlyHere(host: host, only: false) })
        }
    }
}

@MainActor
struct SettingsHub: View {
    let onBack: (() -> Void)?
    let all: [Entry]
    let sync: (String, Bool)?
    let onGo: (Screen) -> Void
    @State private var query: String

    init(onBack: (() -> Void)? = nil, all: [Entry] = [], start: String = "", sync: (String, Bool)? = nil, onGo: @escaping (Screen) -> Void = { _ in }) {
        self.onBack = onBack
        self.all = all
        self.sync = sync
        self.onGo = onGo
        _query = State(initialValue: start)
    }

    var body: some View {
        Page("Settings", onBack: onBack, big: onBack == nil) {
            if query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                shelves
            } else {
                results
            }
        }
        .top { FilterField($query, "Search settings") }
    }

    @ViewBuilder private var results: some View {
        let found = Array(find(query, all: all).prefix(40))
        if found.isEmpty { EmptyNote(.search, "Nothing found", "Try another word.") }
        RowGroup {
            ForEach(found.indices, id: \.self) { i in
                Item(found[i].name, found[i].detail, onClick: found[i].go)
                    .leading { IconTile(found[i].icon) }
                    .trailing { Leads() }
            }
        }
    }

    private var shelves: some View {
        ForEach(SHELVES.indices, id: \.self) { i in
            SectionTitle(SHELVES[i].title)
            RowGroup {
                ForEach(SHELVES[i].places.indices, id: \.self) { j in row(SHELVES[i].places[j]) }
            }
        }
    }

    private func row(_ p: SettingPlace) -> some View {
        let news: (String, Bool)? = p.to == .sync ? sync : nil
        let badge: Color? = news?.1 == true ? goatty.warning.c : nil
        return Item(p.title, news?.0 ?? p.summary, onClick: { onGo(p.to) })
            .leading { IconTile(p.icon, badge: badge) }
            .trailing { Leads() }
    }
}

/// Everything one can look for in the settings. `setup`: with what the host's plugins have.
@MainActor func settingEntries(_ state: AppState, setup: HostSetup?) -> [Entry] {
    var all: [Entry] = []
    for p in SHELVES.flatMap({ $0.places }) {
        all.append(Entry(kind: "Settings", name: p.title, detail: p.summary, words: [p.words], icon: p.icon) { state.go(p.to) })
    }
    for p in SettingsPage.allCases { all += entries(state, of: p.sections, in: p.place) }
    for p in ShellPage.allCases { all += entries(state, of: p.sections(setup?.windows == true), in: p.place) }
    if let setup, setup.config.managed, let prompt = state.core.app.prompt(host: setup.hostId) {
        all += promptEntries(state, prompt)
    }
    for p in setup?.plugins ?? [] {
        all.append(Entry(kind: "Plugin", name: p.name, detail: p.summary, words: [p.id, "plugin"], icon: .puzzle) { state.go(.plugin(p.id)) })
        for x in p.settings {
            all.append(Entry(kind: "Plugin", name: x.label, detail: p.name, words: [x.help], icon: .puzzle) { state.aimAt(x.label, .plugin(p.id)) })
        }
    }
    return all
}

@MainActor private func entries<S>(_ state: AppState, of sections: [SettingsSection<S>], in place: SettingPlace) -> [Entry] {
    sections.flatMap { $0.settings }.map { (x: Setting<S>) -> Entry in
        // What leads somewhere else goes right there.
        let link = x as? LinkSetting<S>
        return Entry(kind: "Settings", name: x.title, detail: place.title, words: [x.words], icon: link?.icon ?? place.icon) {
            if let link { state.go(link.to) } else { state.aimAt(x.title, place.to) }
        }
    }
}

@MainActor private func promptEntries(_ state: AppState, _ prompt: PromptSetup) -> [Entry] {
    var all: [Entry] = []
    let rows: [PromptRow] = [prompt.engine] + prompt.sections.flatMap { $0.rows }
    for r in rows where r.label != "Prompt" {
        let words = [r.detail, r.key.replacingOccurrences(of: "_", with: " ")]
        all.append(Entry(kind: "Settings", name: r.label, detail: "Prompt", words: words, icon: .sliders) { state.aimAt(r.label, .prompt) })
    }
    if !prompt.modules.isEmpty {
        all.append(Entry(kind: "Settings", name: "Parts and their order", detail: "Prompt", words: ["modules segments sort left right side"], icon: .sliders) { state.go(.promptParts) })
    }
    for m in prompt.modules {
        all.append(Entry(kind: "Settings", name: m.label, detail: "Part of the prompt", words: [m.id, m.group], icon: .sliders) { state.aimAt(m.label, .promptParts) })
    }
    return all
}

@MainActor
struct SettingsOfScreen: View {
    let state: AppState
    let page: SettingsPage
    @State private var themes: [ThemeChoice] = []
    @State private var refused = false

    init(state: AppState, page: SettingsPage) {
        self.state = state
        self.page = page
    }

    var body: some View {
        SettingsList(
            page: page, s: state.core.settings, themes: themes,
            onBack: { state.back() }, onGo: { state.go($0) }, onChange: { change($0) }, onDeed: { does($0) }
        )
        .task { themes = await offMain { [core = state.core] in core.app.themes() } }
        .ask($refused) {
            Ask(
                "Your phone keeps goatty silent", confirm: "Phone settings", dismiss: "Not now",
                onConfirm: {
                    refused = false
                    openNotificationSettings()
                },
                onDismiss: { refused = false }
            ) { BodyText("Notifications are off in its settings.") }
        }
    }

    private func change(_ f: @escaping (inout Settings) -> Void) {
        let now = state.core.settings
        var next = now
        f(&next)
        if next.tells.contains(where: { !now.tells.contains($0) }) { askNotificationPermission(refused: { refused = true }) }
        // Nobody could open it again.
        if now.appLock == .off, next.appLock != .off, !hasPasscode() {
            state.say("Set a passcode for this phone first.")
        } else {
            state.run({ [core = state.core] in core.change(f) })
        }
    }

    private func does(_ deed: Deed) {
        switch deed {
        case .forgetComposer:
            Drafts().forgetHistory()
            state.say("History emptied")
        }
    }

    /// Without one there's nobody to ask, and nothing to lock with.
    private func hasPasscode() -> Bool { LAContext().canEvaluatePolicy(.deviceOwnerAuthentication, error: nil) }
}

private extension Settings {
    /// What it may notify about.
    var tells: [String] {
        var all: [String] = []
        if notifyWaiting { all.append("waiting") }
        if notifyDone { all.append("done") }
        if notifyPrograms { all.append("programs") }
        if notifySystem != .never { all.append("system") }
        return all
    }
}

@MainActor
struct SettingsList: View {
    let page: SettingsPage
    let s: Settings
    let themes: [ThemeChoice]
    let onBack: () -> Void
    let onGo: (Screen) -> Void
    let onChange: (@escaping (inout Settings) -> Void) -> Void
    let onDeed: (Deed) -> Void
    /// Where a slider is while it's still held, for the preview.
    @State private var trying: Settings?
    /// Whether the phone lets notifications through.
    @State private var allowed = true
    @Environment(\.scenePhase) private var phase

    init(
        page: SettingsPage, s: Settings, themes: [ThemeChoice] = [], onBack: @escaping () -> Void = {}, onGo: @escaping (Screen) -> Void = { _ in },
        onChange: @escaping (@escaping (inout Settings) -> Void) -> Void = { _ in }, onDeed: @escaping (Deed) -> Void = { _ in }
    ) {
        self.page = page
        self.s = s
        self.themes = themes
        self.onBack = onBack
        self.onGo = onGo
        self.onChange = onChange
        self.onDeed = onDeed
    }

    var body: some View {
        Page(page.title, onBack: onBack) {
            if page == .notifications && !allowed { silenced }
            Sections(sections: page.sections, s: s, onGo: onGo, onChange: onChange, onTry: { trying = $0 }, onDeed: onDeed, now: { now($0) })
        }
        .top(page == .appearance) { TerminalPreview(s: trying ?? s) }
        .onChange(of: s) { trying = nil }
        // Looked up again on the way back from the phone's settings.
        .task(id: phase) { allowed = await notificationsAllowed() }
    }

    private func now(_ link: LinkSetting<Settings>) -> String? {
        if link.to != .themes { return link.now(s) }
        if s.followSystem { return "Follows the phone" }
        return themes.first { $0.id == s.theme }?.name ?? s.theme
    }

    /// The phone has the last word on notifications: nothing below comes through without it.
    private var silenced: some View {
        NoticeCard(goatty.warningTone, "Your phone keeps goatty silent", "Until you allow it, nothing gets through.", icon: .bell) {
            QuietButton("Allow", .bell) {
                askNotificationPermission(refused: { openNotificationSettings() }, answered: { Task { allowed = await notificationsAllowed() } })
            }
        }
    }
}

/// Settings of any kind, drawn from their description.
@MainActor
struct Sections<S>: View {
    let sections: [SettingsSection<S>]
    let s: S
    let onGo: (Screen) -> Void
    let onChange: (@escaping (inout S) -> Void) -> Void
    let onTry: (S) -> Void
    let onDeed: (Deed) -> Void
    let now: (LinkSetting<S>) -> String?

    init(
        sections: [SettingsSection<S>], s: S, onGo: @escaping (Screen) -> Void, onChange: @escaping (@escaping (inout S) -> Void) -> Void,
        onTry: @escaping (S) -> Void = { _ in }, onDeed: @escaping (Deed) -> Void = { _ in }, now: ((LinkSetting<S>) -> String?)? = nil
    ) {
        self.sections = sections
        self.s = s
        self.onGo = onGo
        self.onChange = onChange
        self.onTry = onTry
        self.onDeed = onDeed
        self.now = now ?? { $0.now(s) }
    }

    var body: some View {
        ForEach(sections.indices, id: \.self) { i in
            if let title = sections[i].title { SectionTitle(title) }
            RowGroup {
                ForEach(sections[i].settings.indices, id: \.self) { j in row(sections[i].settings[j]) }
            }
        }
    }

    private func row(_ x: Setting<S>) -> some View {
        let use = SettingUse(s: s, onGo: onGo, onChange: onChange, onTry: onTry, onDeed: onDeed, now: now)
        return Aimed(title: x.title) { x.row(use) }
    }
}

@MainActor
struct PickRow<S, T: Equatable>: View {
    let x: PickSetting<S, T>
    let use: SettingUse<S>

    var body: some View {
        let now = x.get(use.s)
        if x.inline {
            InlinePick(title: x.title, choices: x.choices, now: now, onPick: { pick($0) })
        } else {
            ChoiceRow(x.title, choices(now), chosen: now, onPick: { pick($0) })
        }
    }

    private func choices(_ now: T) -> [Option<T>] {
        if x.choices.contains(where: { $0.value == now }) { return x.choices }
        return x.choices + [Option(now, x.other(now))]
    }

    private func pick(_ v: T) {
        let setting = x
        use.onChange { setting.set(&$0, v) }
    }
}

/// Few short choices, all of them to see.
@MainActor
struct InlinePick<T: Equatable>: View {
    let title: String
    let choices: [Option<T>]
    let now: T
    let onPick: (T) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(title).style(.bodyLarge, goatty.text.c)
            Segments(choices.map { ($0.value, $0.label) }, chosen: now, onPick: onPick)
        }
        .padding(.top, 12).padding(.horizontal, 16).padding(.bottom, 14)
        .frame(maxWidth: .infinity, alignment: .leading).tile()
    }
}

private let OTHER_VALUE = "\u{0}"

/// One of a few, or something typed.
@MainActor
struct WordsRow<S>: View {
    let x: WordsSetting<S>
    let use: SettingUse<S>
    @State private var asking = false

    init(x: WordsSetting<S>, use: SettingUse<S>) {
        self.x = x
        self.use = use
    }

    private var known: Bool {
        let now = x.get(use.s)
        return x.choices.contains { $0.value == now }
    }

    private var choices: [Option<String?>] {
        let now = x.get(use.s)
        var all = x.choices
        if !known { all.append(Option(now, now ?? "")) }
        all.append(Option(OTHER_VALUE, "Something else", x.ask))
        return all
    }

    var body: some View {
        ChoiceRow(x.title, choices, chosen: x.get(use.s)) { value in
            if value == OTHER_VALUE { askSoon() } else { take(value) }
        }
        .ask($asking) {
            TextDialog(
                title: x.title, start: known ? "" : x.get(use.s) ?? "", placeholder: x.placeholder, hint: x.ask,
                onDismiss: { asking = false },
                onText: { text in
                    asking = false
                    take(text.isEmpty ? nil : text)
                }
            )
        }
    }

    private func take(_ value: String?) {
        let setting = x
        use.onChange { setting.set(&$0, value) }
    }

    /// Only once the choices are gone is there room for the question.
    private func askSoon() {
        Task {
            try? await Task.sleep(for: .milliseconds(550))
            asking = true
        }
    }
}

/// Several texts below a title, each with a way to take it out.
@MainActor
struct TextsRow: View {
    let title: String
    let detail: String?
    let add: String
    let placeholder: String
    let now: [String]
    let problem: (String) -> String?
    let onChange: ([String]) -> Void
    @State private var asking = false

    init(title: String, detail: String?, add: String, placeholder: String, now: [String], problem: @escaping (String) -> String? = { _ in nil }, onChange: @escaping ([String]) -> Void) {
        self.title = title
        self.detail = detail
        self.add = add
        self.placeholder = placeholder
        self.now = now
        self.problem = problem
        self.onChange = onChange
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(title).style(.bodyLarge, goatty.text.c)
            if let detail, !detail.isEmpty {
                Text(detail).style(.bodyMedium, goatty.muted.c).padding(.top, 3).padding(.trailing, 10)
            }
            ForEach(now.indices, id: \.self) { i in line(now[i]) }
            TextAction(add) { asking = true }.padding(.leading, -12)
        }
        .padding(.top, 12).padding(.leading, 16).padding(.bottom, 6).padding(.trailing, 6)
        .frame(maxWidth: .infinity, alignment: .leading).tile()
        .ask($asking) {
            TextDialog(
                title: add, start: "", placeholder: placeholder, hint: nil, confirm: "Add", problem: problem,
                onDismiss: { asking = false },
                onText: { text in
                    asking = false
                    if !text.isEmpty && !now.contains(text) { onChange(now + [text]) }
                }
            )
        }
    }

    private func line(_ text: String) -> some View {
        HStack(spacing: 0) {
            Text(verbatim: text).style(.bodyMedium, goatty.text.c, mono: true).frame(maxWidth: .infinity, alignment: .leading)
            IconAction(.x, "Remove \(text)") { onChange(now.filter { $0 != text }) }
        }
    }
}

/// Asks for one line that isn't a name but something a computer reads.
@MainActor
struct TextDialog: View {
    let title: String
    let placeholder: String
    let hint: String?
    let confirm: String
    let problem: (String) -> String?
    let onDismiss: () -> Void
    let onText: (String) -> Void
    @State private var text: String

    init(
        title: String, start: String, placeholder: String, hint: String?, confirm: String = "Save",
        problem: @escaping (String) -> String? = { _ in nil }, onDismiss: @escaping () -> Void, onText: @escaping (String) -> Void
    ) {
        self.title = title
        self.placeholder = placeholder
        self.hint = hint
        self.confirm = confirm
        self.problem = problem
        self.onDismiss = onDismiss
        self.onText = onText
        _text = State(initialValue: start)
    }

    var body: some View {
        let clean = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let wrong: String? = clean.isEmpty ? nil : problem(clean)
        let done: () -> Void = { if wrong == nil { onText(clean) } }
        Ask(title, confirm: confirm, enabled: wrong == nil, onConfirm: done, onDismiss: onDismiss) {
            Field($text, title, placeholder: placeholder, hint: hint, error: wrong, mono: true, first: true, onGo: done)
        }
    }
}

/// The name and the value on one line, the slider below it between the buttons
/// for single steps. It changes the setting when it's let go.
@MainActor
struct AmountRow: View {
    let title: String
    let range: ClosedRange<Float>
    let step: Float
    let show: (Float) -> String
    let value: Float
    let onTry: (Float) -> Void
    let onChange: (Float) -> Void
    @State private var at: Float

    init(title: String, range: ClosedRange<Float>, step: Float, show: @escaping (Float) -> String, value: Float, onTry: @escaping (Float) -> Void = { _ in }, onChange: @escaping (Float) -> Void) {
        self.title = title
        self.range = range
        self.step = step
        self.show = show
        self.value = value
        self.onTry = onTry
        self.onChange = onChange
        _at = State(initialValue: value)
    }

    private func snap(_ v: Float) -> Float {
        let snapped = ((v - range.lowerBound) / step).rounded() * step + range.lowerBound
        return min(max(snapped, range.lowerBound), range.upperBound)
    }

    private func go(_ by: Float) {
        let to = snap(at + by * step)
        if to == at { return }
        at = to
        onChange(to)
    }

    private var held: Binding<Float> {
        Binding(get: { min(max(at, range.lowerBound), range.upperBound) }, set: { v in
            let to = snap(v)
            if to != at {
                at = to
                onTry(to)
            }
        })
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 0) {
                Text(title).style(.bodyLarge, goatty.text.c).frame(maxWidth: .infinity, alignment: .leading)
                Text(show(at)).style(.titleMedium, goatty.accentText.c)
            }
            .padding(.horizontal, 16)
            HStack(spacing: 4) {
                IconAction(.minus, "\(title): less", enabled: at > range.lowerBound) { go(-1) }
                slider
                IconAction(.plus, "\(title): more", enabled: at < range.upperBound) { go(1) }
            }
            .padding(.horizontal, 4)
        }
        .padding(.top, 12).padding(.bottom, 6).tile()
        .onChange(of: value) { at = value }
    }

    private var slider: some View {
        Slider(value: held, in: range, onEditingChanged: { editing in if !editing { onChange(at) } })
            .tint(goatty.primary.c)
            .accessibilityLabel(title)
            .accessibilityValue(show(at))
            .accessibilityAdjustableAction { direction in
                switch direction {
                case .increment: go(1)
                case .decrement: go(-1)
                @unknown default: break
                }
            }
    }
}
