import SwiftUI

struct PluginsScreen: View {
    let state: AppState
    @State private var gallery = false

    init(state: AppState) { self.state = state }

    var body: some View {
        HostPage(state: state, title: "Plugins", top: {
            Segments([(false, "Installed"), (true, "Get more")], chosen: gallery, icons: [.puzzle, .download]) { gallery = $0 }
        }, scroll: false, about: ["plugins."]) { s in
            if gallery {
                MorePlugins(state: state, setup: s).id(s.hostId)
            } else {
                PluginsHere(state: state, setup: s) { gallery = true }
            }
        }
    }
}

/// The installed ones, after what the hosts still lack for them.
private struct PluginsHere: View {
    let state: AppState
    let setup: HostSetup
    let onMore: () -> Void

    /// The other hosts that have the same setup.
    private var others: [String] {
        guard case .all = setup.reach else { return [] }
        return state.core.sync.hosts.filter { $0.follows && $0.connected && $0.hostId != setup.hostId }.compactMap(\.hostId)
    }

    /// What a host lacks is its own business, also where all have the same setup.
    private var lacking: [HostSetup] {
        let all = [setup] + others.compactMap { state.core.setups[$0] }
        return all.filter { h in state.fitting?.host == h.hostId || h.plugins.contains { $0.unfitted && $0.enabled } }
    }

    var body: some View {
        let lacking = self.lacking
        let others = self.others
        InstalledPlugins(all: setup.plugins, head: {
            if !lacking.isEmpty {
                VStack(spacing: 12) {
                    ForEach(lacking, id: \.hostId) { h in ToolsNotice(state: state, setup: h) }
                }
                .padding(.bottom, 14)
            }
        }, onSwitch: { p, on in
            state.edit { [core = state.core, host = setup.hostId] in try core.app.setPluginOn(host: host, plugin: p.id, on: on) }
        }, onMore: onMore, onOpen: { state.go(.plugin($0.id)) })
        .task(id: others) {
            for h in others { state.edit { [core = state.core] in core.app.loadSetup(host: h) } }
        }
        .watching(state.core, .sync)
    }
}

/// What the registry has.
private struct MorePlugins: View {
    let state: AppState
    let setup: HostSetup
    @State private var offers: Result<[PluginOffer], Error>?
    @State private var round = 0

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Gallery(offers: offers, onAgain: {
                offers = nil
                round += 1
            }, onOpen: { state.go($0.installed ? .plugin($0.id) : .installPlugin($0.id)) })
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .task(id: [setup.hostId, "\(setup.plugins.count)", "\(round)"]) {
            state.run({ [core = state.core, host = setup.hostId, fresh = round > 0] in
                try core.app.pluginOffers(host: host, refresh: fresh)
            }, done: { offers = .success($0) }, failed: { offers = .failure($0) })
        }
    }
}

struct InstalledPlugins<Head: View>: View {
    let all: [PluginCard]
    @ViewBuilder let head: () -> Head
    var onSwitch: (PluginCard, Bool) -> Void = { _, _ in }
    var onMore: () -> Void = {}
    var onOpen: (PluginCard) -> Void = { _ in }

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 2) {
                head()
                // Something to do comes first, then what one chose, then what was there anyway.
                section("Updates", all.filter { $0.update != nil })
                section("Added by you", all.filter { $0.update == nil && !$0.builtin })
                section("Comes with goatty", all.filter { $0.update == nil && $0.builtin })
                RowGroup {
                    Item("Get more plugins", "For Git, Docker, files and more", icon: .download, onClick: onMore).trailing { Leads() }
                }
                .padding(.top, 14)
            }
            .padding(.bottom, 80)
        }
    }

    @ViewBuilder private func section(_ title: String, _ cards: [PluginCard]) -> some View {
        if !cards.isEmpty {
            SectionTitle(title).padding(.bottom, 8)
            group(cards, key: { $0.id }) { p in row(p) }
        }
    }

    private func note(_ p: PluginCard) -> String? {
        if let why = p.incompatible { return why }
        if p.unfitted { return "Not installed yet" }
        return p.missing.isEmpty ? nil : "Needs " + p.missing.joined(separator: ", ")
    }

    private func row(_ p: PluginCard) -> some View {
        Item(p.name, note(p) ?? p.summary, titleColor: p.enabled ? goatty.text.c : goatty.muted.c, onClick: { onOpen(p) })
            .leading { IconTile(.puzzle, tint: p.enabled ? goatty.accentText.c : goatty.faint.c, back: p.enabled ? goatty.accentSoft.c : goatty.control.c) }
            .controls {
                if p.update != nil { Pill("Update", goatty.accentTone) }
                Flip(on: p.enabled, onChange: { onSwitch(p, $0) }).accessibilityLabel(p.name)
            }
    }
}

struct Gallery: View {
    let offers: Result<[PluginOffer], Error>?
    var onAgain: () -> Void = {}
    var onOpen: (PluginOffer) -> Void = { _ in }
    @State private var query = ""

    var body: some View {
        switch offers {
        case nil:
            Waiting(what: "Asking the registry")
        case .failure(let e)?:
            EmptyNote(.circleX, "Couldn't get the list", e.words) {
                QuietButton("Try again", .refresh, action: onAgain)
            }
        case .success(let all)?:
            list(all)
        }
    }

    private func matches(_ all: [PluginOffer]) -> [PluginOffer] {
        let wanted = query.stripped
        if wanted.isEmpty { return all }
        let labels = all.map { ([$0.name, $0.summary, $0.group] + $0.words).joined(separator: "\n") }
        return search(query: wanted, labels: labels).map { all[Int($0.index)] }
    }

    private func list(_ all: [PluginOffer]) -> some View {
        let shown = matches(all)
        return VStack(alignment: .leading, spacing: 12) {
            FilterField($query, "Search plugins")
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 2) {
                    if shown.isEmpty { EmptyNote(.search, "Nothing found") }
                    if query.stripped.isEmpty {
                        ForEach(shown.bucketed(by: { $0.group })) { b in
                            if !b.id.isEmpty { SectionTitle(b.id).padding(.bottom, 8) }
                            group(b.items, key: { $0.id }) { p in row(p) }
                        }
                    } else {
                        group(shown, key: { $0.id }) { p in row(p) }
                    }
                }
                .padding(.bottom, 80)
            }
        }
    }

    private func row(_ p: PluginOffer) -> some View {
        Item(p.name, p.incompatible ?? p.summary, onClick: { onOpen(p) })
            .leading { IconTile(.puzzle, tint: p.incompatible == nil ? goatty.text.c : goatty.faint.c) }
            .trailing {
                if p.installed { Pill("Installed", goatty.successTone) } else { Leads() }
            }
    }
}

// ---- one plugin ----

struct PluginActions {
    var `switch`: (Bool) -> Void = { _ in }
    var set: (PluginSetting, [String]?) -> Void = { _, _ in }
    var secret: (PluginSetting, String?) -> Void = { _, _ in }
    var update: () -> Void = {}
    var go: (Screen) -> Void = { _ in }
}

struct PluginScreen: View {
    let state: AppState
    let id: String
    @State private var menu = false
    @State private var removing = false

    init(state: AppState, id: String) {
        self.state = state
        self.id = id
    }

    var body: some View {
        let name = state.shownSetup?.plugins.first { $0.id == id }?.name ?? "Plugin"
        HostPage(state: state, title: name, actions: { s in actions(s) }, inner: true) { s in
            page(s)
        }
        .loadingSetup(state)
    }

    @ViewBuilder private func actions(_ s: HostSetup) -> some View {
        if let p = s.plugins.first(where: { $0.id == id }) {
            IconAction(.ellipsis, "More", tint: goatty.text.c) { menu = true }
                .dropdown($menu) {
                    if let page = p.homepage {
                        MenuItem("Its website", .externalLink) { openWeb(page) }
                    }
                    MenuItem("Reset its settings", .rotateCcw, enabled: p.settings.contains(where: { $0.changed })) {
                        state.edit { [core = state.core, host = s.hostId, id] in try core.app.resetPlugin(host: host, plugin: id) }
                    }
                    if !p.builtin {
                        MenuItem("Remove", .trash, danger: true) { removing = true }
                    }
                }
                .ask($removing) {
                    Ask("Remove \(p.name)?", confirm: "Remove", danger: true, onConfirm: { remove(s.hostId, p.name) }, onDismiss: { removing = false }) {
                        BodyText(lost(s.reach) + "Its settings are kept in case it comes back.")
                    }
                }
        }
    }

    private func lost(_ reach: Reach) -> String {
        if case .all = reach { return "All synced hosts lose it, with what it brought. " }
        return "What it brought goes with it. "
    }

    private func remove(_ host: String, _ name: String) {
        removing = false
        state.run({ [core = state.core, id] in
            try core.app.uninstallPlugin(host: host, plugin: id)
            core.reread(.setup)
        }, done: {
            state.back()
            state.say("Removed \(name)")
        })
    }

    @ViewBuilder private func page(_ s: HostSetup) -> some View {
        if let p = s.plugins.first(where: { $0.id == id }) {
            PluginPage(p: p, does: does(s.hostId), aim: state.aim.at) {
                ToolsNotice(state: state, setup: only(s, p))
            }
        } else {
            EmptyNote(.puzzle, "Not on this host")
        }
    }

    private func only(_ s: HostSetup, _ p: PluginCard) -> HostSetup {
        var one = s
        one.plugins = [p]
        return one
    }

    private func does(_ host: String) -> PluginActions {
        PluginActions(
            switch: { on in
                state.edit { [core = state.core, id] in try core.app.setPluginOn(host: host, plugin: id, on: on) }
            },
            set: { x, v in
                state.edit { [core = state.core, id] in try core.app.setPluginSetting(host: host, plugin: id, setting: x.id, value: v) }
            },
            secret: { x, v in
                state.run({ [core = state.core, id] in
                    try core.app.setPluginSecret(host: host, plugin: id, setting: x.id, value: v)
                    core.reread(.setup)
                }, done: { state.say(v == nil ? "Forgotten" : "Kept on the host") })
            },
            update: { state.go(.installPlugin(id)) },
            go: { state.go($0) }
        )
    }
}

/// Its first lines, and the rest for whoever wants to know.
private struct LongText: View {
    let text: String
    @State private var all = false
    @State private var shown: CGFloat = 0
    @State private var full: CGFloat = 0

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(text).style(.bodyMedium, goatty.muted.c).lineLimit(all ? nil : 3)
                .measure { shown = $0.height }
                .background(alignment: .topLeading) {
                    Text(text).style(.bodyMedium).fixedSize(horizontal: false, vertical: true).hidden().measure { full = $0.height }
                }
            if all || full > shown + 1 {
                TextAction(all ? "Show less" : "Show more") { all.toggle() }.offset(x: -12)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 4)
    }
}

struct PluginPage<Tools: View>: View {
    private let p: PluginCard
    private let does: PluginActions
    private let aim: String?
    private let tools: () -> Tools
    @State private var all: Bool

    /// `aim`: the setting the search leads to.
    init(p: PluginCard, does: PluginActions = PluginActions(), aim: String? = nil, @ViewBuilder tools: @escaping () -> Tools) {
        self.p = p
        self.does = does
        self.aim = aim
        self.tools = tools
        _all = State(initialValue: p.settings.contains { $0.advanced && $0.label == aim })
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            notices
            LongText(text: p.description.stripped.isEmpty ? p.summary : p.description.stripped).id(p.description)
            RowGroup { SwitchItem(p.enabled ? "On" : "Off", on: p.enabled, onChange: does.switch) }
            if p.enabled {
                settings
                brings
                BodyText(about, goatty.faint.c)
            }
        }
    }

    private var about: String { "Version \(p.version), " + (p.personal ? "your own" : "by \(p.publisher)") }

    @ViewBuilder private var notices: some View {
        if let update = p.update {
            NoticeCard(goatty.accentTone, "Version \(update) is there", icon: .download) {
                QuietButton("Look at the update", .download, action: does.update)
            }
        }
        if let why = p.incompatible { NoticeCard(goatty.warningTone, "Doesn't work here", why, icon: .triangleAlert) }
        if p.unfitted {
            tools()
        } else if !p.missing.isEmpty {
            NoticeCard(goatty.warningTone, "Needs " + p.missing.joined(separator: ", "), "Install it on the host, and this plugin works.", icon: .triangleAlert)
        }
    }

    @ViewBuilder private var settings: some View {
        let plain = p.settings.filter { !$0.advanced }
        let more = p.settings.filter { $0.advanced }
        ForEach(plain.bucketed(by: { $0.group })) { b in
            SectionTitle(b.id ?? "Settings")
            rows(b.items)
        }
        if !more.isEmpty {
            RowGroup {
                Item(all ? "Fewer settings" : "More settings", icon: .sliders, onClick: { all.toggle() })
                    .trailing { Glyph(all ? .chevronUp : .chevronDown, size: 18, tint: goatty.faint.c) }
            }
            if all { rows(more) }
        }
    }

    private func rows(_ settings: [PluginSetting]) -> some View {
        RowGroup {
            ForEach(settings, id: \.id) { x in
                Aimed(title: x.label) { PluginRow(x: x, does: does) }
            }
        }
    }

    @ViewBuilder private var brings: some View {
        if !p.brings.isEmpty {
            SectionTitle("What it brings")
            RowGroup {
                ForEach(p.brings, id: \.self) { b in brought(b) }
            }
        }
    }

    private func place(_ brought: String) -> Screen? {
        let places: [(String, Screen)] = [("alias", .aliases), ("snippet", .snippets), ("expansion", .expansions), ("command", .commands)]
        return places.first { brought.contains($0.0) }?.1
    }

    @ViewBuilder private func brought(_ b: String) -> some View {
        if let to = place(b) {
            Item(b, onClick: { does.go(to) }).trailing { Leads() }
        } else {
            Item(b)
        }
    }
}

/// A setting of a plugin, as the plugin describes it.
private struct PluginRow: View {
    let x: PluginSetting
    let does: PluginActions
    @State private var asking = false

    private var help: String? { x.help.stripped.isEmpty ? nil : x.help }

    private func put(_ value: String) { does.set(x, [value]) }

    var body: some View {
        switch x.control {
        case .`switch`(let on):
            SwitchItem(x.label, help, on: on) { put(String($0)) }
        case .choice(let value, let options):
            ChoiceRow(x.label, options.map { Option($0.value, $0.label) }, chosen: value) { put($0) }
        case .number(let value, let low, let high, let step, let unit):
            number(value, low, high, step, unit)
        case .text(let value, let placeholder, _):
            Item(x.label, value.stripped.isEmpty ? help : value, onClick: { asking = true })
                .trailing { Glyph(.pencil, size: 16, tint: goatty.faint.c).padding(.trailing, 6) }
                .ask($asking) {
                    TextDialog(title: x.label, start: value, placeholder: placeholder, hint: help, onDismiss: { asking = false }, onText: {
                        asking = false
                        put($0)
                    })
                }
        case .several(let items, let placeholder, _):
            TextsRow(title: x.label, detail: help, add: "Add", placeholder: placeholder, now: items, onChange: { does.set(x, $0) })
        case .secret(let kept):
            Item(x.label, kept ? "Kept on the host" : help ?? "Not set", icon: .keyRound, onClick: { asking = true })
                .ask($asking) {
                    SecretDialog(title: x.label, help: help, kept: kept, onDismiss: { asking = false }, onSave: { does.secret(x, $0) })
                }
        }
    }

    private func shown(_ n: Int64, _ unit: String) -> String { unit.isEmpty ? "\(n)" : "\(n) \(unit)" }

    private func problem(_ text: String, _ low: Int64?, _ high: Int64?) -> String? {
        guard let n = Int64(text) else { return "A whole number" }
        if let low, n < low { return "At least \(low)" }
        if let high, n > high { return "At most \(high)" }
        return nil
    }

    /// Whether there are few enough steps to slide through.
    private func slides(_ low: Int64, _ high: Int64, _ step: Int64) -> Bool {
        low < high && (high - low) / max(step, 1) <= 200
    }

    @ViewBuilder private func number(_ value: Int64, _ low: Int64?, _ high: Int64?, _ step: Int64, _ unit: String) -> some View {
        if let low, let high, slides(low, high, step) {
            AmountRow(title: x.label, range: Float(low)...Float(high), step: Float(step), show: { shown(Int64($0.rounded()), unit) }, value: Float(value), onChange: { put(String(Int64($0.rounded()))) })
        } else {
            Item(x.label, shown(value, unit), onClick: { asking = true })
                .ask($asking) {
                    TextDialog(title: x.label, start: String(value), placeholder: "", hint: help, problem: { problem($0, low, high) }, onDismiss: { asking = false }, onText: {
                        asking = false
                        put($0)
                    })
                }
        }
    }
}

private struct SecretDialog: View {
    let title: String
    let help: String?
    let kept: Bool
    let onDismiss: () -> Void
    let onSave: (String?) -> Void
    @State private var text = ""

    private var forget: (() -> Void)? {
        guard kept else { return nil }
        return {
            onDismiss()
            onSave(nil)
        }
    }

    var body: some View {
        Ask(title, confirm: "Save", dismiss: kept ? "Forget it" : "Cancel", enabled: !text.isEmpty, onConfirm: {
            onDismiss()
            onSave(text)
        }, onDismiss: onDismiss, onOther: forget) {
            if let help { BodyText(help, goatty.muted.c) }
            Secret($text, title, hint: "It stays on the host, for this plugin only.")
        }
    }
}

// ---- installing ----

struct InstallPluginScreen: View {
    let state: AppState
    let id: String
    @State private var plan: Result<PluginPlan, Error>?
    @State private var busy = false
    @State private var progress: PluginProgress?

    init(state: AppState, id: String) {
        self.state = state
        self.id = id
    }

    private var title: String {
        if case .success(let p)? = plan { return p.name }
        return "Plugin"
    }

    var body: some View {
        HostPage(state: state, title: title, inner: true) { s in
            content(s)
        }
    }

    private func content(_ s: HostSetup) -> some View {
        let host = s.hostId
        let all = if case .all = s.reach { true } else { false }
        return VStack(alignment: .leading, spacing: 12) {
            PlanPage(plan: plan, busy: busy, progress: progress, all: all, onCancel: { cancel(host) }, onAgree: { install(host, $0) })
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .task(id: host) {
            state.run({ [core = state.core, id] in try core.app.planPlugin(host: host, plugin: id) }, done: { plan = .success($0) }, failed: { plan = .failure($0) })
        }
        .task(id: busy) {
            while busy, !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(500))
                state.run({ [core = state.core, id] in try core.app.pluginInstalls(host: host)[id] }, done: { if busy { progress = $0 } }, failed: { _ in })
            }
        }
    }

    private func cancel(_ host: String) {
        state.run({ [core = state.core, id] in try core.app.cancelPlugin(host: host, plugin: id) })
    }

    private func install(_ host: String, _ agreed: PluginPlan) {
        busy = true
        state.run({ [core = state.core] in
            try core.app.installPlugin(host: host, plan: agreed)
            core.reread(.setup)
        }, done: {
            busy = false
            state.back()
            state.go(.plugin(id))
            state.say(agreed.replaces == nil ? "\(agreed.name) is installed" : "\(agreed.name) is up to date")
        }, failed: { e in
            busy = false
            if progress != .cancelled { state.say(e.words) }
            progress = nil
        })
    }
}

struct PlanPage: View {
    let plan: Result<PluginPlan, Error>?
    var busy = false
    var progress: PluginProgress?
    var all = false
    var onCancel: () -> Void = {}
    var onAgree: (PluginPlan) -> Void = { _ in }

    var body: some View {
        switch plan {
        case nil:
            Waiting(what: "Reading what it does")
        case .failure(let e)?:
            EmptyNote(.circleX, "This can't be installed", e.words)
        case .success(let p)?:
            VStack(alignment: .leading, spacing: 12) {
                head(p)
                items(p)
                code(p)
            }
        }
    }

    @ViewBuilder private func head(_ p: PluginPlan) -> some View {
        BodyText(p.description.stripped)
        HStack(spacing: 6) {
            if p.verified {
                Pill("Reviewed", goatty.successTone, icon: .shieldCheck)
            } else {
                Pill("Not reviewed", goatty.warningTone, icon: .triangleAlert)
            }
            Pill(p.version)
            if let license = p.license { Pill(license) }
        }
        if !p.warnings.isEmpty { NoticeCard(goatty.warningTone, "Good to know", p.warnings.joined(separator: "\n"), icon: .info) }
        if !p.requires.isEmpty { NoticeCard(goatty.warningTone, "Needs " + p.requires.joined(separator: ", "), "goatty doesn't install that.", icon: .package) }
        if busy {
            Working(progress: progress)
            QuietButton("Cancel", .x, wide: true, action: onCancel)
        } else {
            PrimaryButton(p.replaces == nil ? "Install" : "Update", .download, wide: true) { onAgree(p) }
            if all { BodyText("All synced hosts get it.", goatty.muted.c) }
        }
    }

    @ViewBuilder private func items(_ p: PluginPlan) -> some View {
        if !p.items.isEmpty {
            SectionTitle("What it does")
            RowGroup {
                ForEach(p.items.indices, id: \.self) { n in
                    let i = p.items[n]
                    Expandable(title: i.title, detail: i.meaning, icon: i.serious ? .triangleAlert : .check, serious: i.serious, more: i.details.joined(separator: "\n"))
                }
                if p.download > 0 { Item("Downloads " + downloadSize(p.download), icon: .download) }
                if !p.also.isEmpty { Item("Brings other plugins", p.also.joined(separator: ", "), icon: .puzzle) }
            }
        }
    }

    @ViewBuilder private func code(_ p: PluginPlan) -> some View {
        if !p.code.isEmpty {
            SectionTitle("Its code")
            RowGroup {
                ForEach(p.code.indices, id: \.self) { n in
                    Expandable(title: p.code[n].name, detail: nil, icon: .code, serious: false, more: p.code[n].text)
                }
            }
        }
    }
}

/// In the app's language, not the phone's: `1.3 MB`.
private func downloadSize(_ bytes: UInt64) -> String {
    let units = ["B", "kB", "MB", "GB", "TB"]
    var n = Double(bytes)
    var unit = 0
    while n >= 999.5 && unit < units.count - 1 {
        n /= 1000
        unit += 1
    }
    var number = String(format: unit == 0 || n >= 99.95 ? "%.0f" : "%.1f", n)
    if number.hasSuffix(".0") { number.removeLast(2) }
    return "\(number) \(units[unit])"
}

private struct Expandable: View {
    let title: String
    let detail: String?
    let icon: Icon
    let serious: Bool
    let more: String
    @State private var open = false

    var body: some View {
        let has = !more.stripped.isEmpty
        let tap: (() -> Void)? = has ? { open.toggle() } : nil
        Item(title, detail, icon: icon, iconTint: serious ? goatty.warning.c : goatty.muted.c, onClick: tap)
            .trailing {
                if has { Glyph(open ? .chevronUp : .chevronDown, size: 18, tint: goatty.faint.c) }
            }
        if open { CodeBlock(more) }
    }
}

private struct Working: View {
    let progress: PluginProgress?

    private var now: (String, Double?) {
        switch progress {
        case .downloading(let program, let done, let total)?:
            return ("Downloading \(program)", total > 0 ? min(1, Double(done) / Double(total)) : nil)
        case .activating?, .done?:
            return ("Setting it up", nil)
        default:
            return ("Starting", nil)
        }
    }

    var body: some View {
        let text = now.0
        let part = now.1
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                if part == nil { Spinner() }
                Text(part.map { "\(text), \(Int(($0 * 100).rounded())) %" } ?? text).style(.bodyMedium, goatty.text.c)
            }
            if let part { ProgressView(value: part).tint(goatty.accent.c) }
        }
        .frame(maxWidth: .infinity, alignment: .leading).padding(.vertical, 8)
    }
}
