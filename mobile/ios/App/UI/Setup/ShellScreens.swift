import SwiftUI

extension AppState {
    /// Change one of the values a host's shells are set up with.
    func configure(_ host: String, change: @escaping @Sendable (inout HostConfig) -> Void) {
        edit({ [core] in
            var config = core.app.setup(host: host).config
            change(&config)
            try core.app.setHostConfig(host: host, config: config)
        })
    }

    /// The same, for a change that gives a new value.
    func configure(_ host: String, change: @escaping @Sendable (HostConfig) -> HostConfig) {
        edit({ [core] in try core.app.setHostConfig(host: host, config: change(core.app.setup(host: host).config)) })
    }
}

struct ShellScreen: View {
    let state: AppState
    let page: ShellPage

    var body: some View {
        HostPage(state: state, title: page.title, about: page.about) { s in
            settings(s)
        }
    }

    /// The host's name, where the page changes what all synced hosts share.
    private func only(_ s: HostSetup) -> String? {
        guard case .all = s.reach else { return nil }
        let hosts = state.core.hosts
        return hosts.first { $0.host.id == s.hostId }.map { hosts.nameOf($0.host) }
    }

    @ViewBuilder private func settings(_ s: HostSetup) -> some View {
        if !s.config.managed {
            // Nothing else here does anything without it.
            unmanaged(s)
            BodyText("Off: your own configuration runs unchanged.", goatty.muted.c)
        } else {
            Sections(sections: page.sections(s.windows, only: only(s)), s: s.config, onGo: { state.go($0) }, onChange: { state.configure(s.hostId, change: $0) })
            if only(s) != nil && page != .history { BodyText("To set these for another host, pick it at the top.", goatty.muted.c) }
            if page == .history { Finding(state: state, s: s) }
        }
    }

    private func unmanaged(_ s: HostSetup) -> some View {
        let first = page == .shell ? page.sections(s.windows).first : nil
        let one = SettingsSection(title: nil, settings: first?.settings ?? [ShellPage.managed(s.windows)])
        return Sections(sections: [one], s: s.config, onGo: { state.go($0) }, onChange: { state.configure(s.hostId, change: $0) })
    }
}

/// The plugins that search the history, where people look for them.
private struct Finding: View {
    let state: AppState
    let s: HostSetup

    var body: some View {
        if let fzf = s.plugins.first(where: { $0.id == "fzf" }) {
            let tab = s.plugins.first { $0.id == "fzf-tab" }
            SectionTitle("Search")
            RowGroup {
                SwitchItem("Fuzzy history search", "Ctrl+R searches as you type", on: fzf.enabled) { turn(fzf.id, $0) }
                if let tab {
                    SwitchItem("Fuzzy Tab completion", "Tab opens the matches as a list", on: tab.enabled && fzf.enabled, enabled: fzf.enabled) { turn(tab.id, $0) }
                }
            }
        }
    }

    private func turn(_ plugin: String, _ on: Bool) {
        let host = s.hostId
        state.edit({ [core = state.core] in try core.app.setPluginOn(host: host, plugin: plugin, on: on) })
    }
}

struct FoldersScreen: View {
    let state: AppState

    var body: some View {
        HostPage(state: state, title: "Your folders", inner: true, one: true) { s in
            RowGroup {
                TextsRow(
                    title: "Folders for programs", detail: "Programs in them work in every new shell.", add: "Add a folder",
                    placeholder: s.windows ? "C:\\tools\\bin" : "~/bin", now: s.config.path,
                    problem: { state.core.app.pathProblem(host: s.hostId, dir: $0) },
                    onChange: { all in state.configure(s.hostId) { $0.path = all } }
                )
            }
        }
    }
}

// ---- aliases from the user's own files ----

struct FoundAliasesScreen: View {
    let state: AppState

    var body: some View {
        HostPage(state: state, title: "Copy your aliases", inner: true) { s in
            FoundOnHost(state: state, host: s.hostId)
        }
    }
}

private struct FoundOnHost: View {
    let state: AppState
    let host: String
    @State private var found: Result<[FoundAlias], Error>?

    init(state: AppState, host: String) {
        self.state = state
        self.host = host
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            FoundAliasesPage(found: found, onTake: { take($0) })
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .task(id: host) {
            state.run({ [core = state.core, host] in try core.app.foundAliases(host: host) }, done: { found = .success($0) }, failed: { found = .failure($0) })
        }
    }

    private func take(_ picked: [FoundAlias]) {
        state.edit({ [core = state.core, host] in try core.app.takeOverAliases(host: host, aliases: picked) }, done: {
            state.say(picked.count == 1 ? "Copied 1 alias" : "Copied \(picked.count) aliases")
            state.back()
        })
    }
}

struct FoundAliasesPage: View {
    let found: Result<[FoundAlias], Error>?
    var onTake: ([FoundAlias]) -> Void = { _ in }

    var body: some View {
        switch found {
        case nil:
            Waiting(what: "Reading your startup files")
        case .failure(let error)?:
            EmptyNote(.circleX, "Couldn't read them", error.words)
        case .success(let all)?:
            if all.isEmpty {
                EmptyNote(.circleCheck, "Nothing left to copy", "goatty has every alias your shell defines.")
            } else {
                // A new list starts with its own choice.
                AliasPicker(all: all, onTake: onTake).id(all)
            }
        }
    }
}

private struct AliasPicker: View {
    let all: [FoundAlias]
    let onTake: ([FoundAlias]) -> Void
    @State private var picked: Set<FoundAlias>

    init(all: [FoundAlias], onTake: @escaping ([FoundAlias]) -> Void) {
        self.all = all
        self.onTake = onTake
        // What a framework defines comes in the hundreds, and nobody chose it.
        _picked = State(initialValue: Set(all.filter { $0.own }))
    }

    var body: some View {
        PrimaryButton(picked.isEmpty ? "Copy" : "Copy \(picked.count)", .copy, wide: true, enabled: !picked.isEmpty) {
            onTake(all.filter { picked.contains($0) })
        }
        part("From your files", all.filter { $0.own })
        part("From what they load", all.filter { !$0.own })
    }

    @ViewBuilder private func part(_ title: String, _ aliases: [FoundAlias]) -> some View {
        if !aliases.isEmpty {
            SectionTitle(title)
            LazyVStack(spacing: 2) {
                ForEach(aliases.indices, id: \.self) { i in
                    RowGroupPart(first: i == 0, last: i == aliases.count - 1) { row(aliases[i]) }
                }
            }
        }
    }

    private func row(_ a: FoundAlias) -> some View {
        let on = picked.contains(a)
        return Item(a.suffix ? ".\(a.name)" : a.name, a.command, detailLines: 1, on: on, onClick: { picked.formSymmetricDifference([a]) })
        .trailing { TickBox(on: on) }
    }
}

private struct TickBox: View {
    let on: Bool

    var body: some View {
        ZStack {
            RoundedRectangle(cornerRadius: 5, style: .continuous).fill(on ? goatty.primary.c : Color.clear)
            RoundedRectangle(cornerRadius: 5, style: .continuous).strokeBorder(on ? goatty.primary.c : goatty.muted.c, lineWidth: 2)
            if on { Glyph(.check, size: 14, tint: goatty.onPrimary.c) }
        }
        .frame(width: 20, height: 20).padding(.trailing, 6)
    }
}

struct Waiting: View {
    let what: String

    var body: some View {
        HStack(spacing: 12) {
            Spinner()
            Text(what).style(.bodyMedium, goatty.muted.c)
        }
        .frame(maxWidth: .infinity).padding(.vertical, 48)
    }
}

// ---- looking after it ----

struct HealthScreen: View {
    let state: AppState

    var body: some View {
        HostPage(state: state, title: "Shell check", one: true) { s in
            HealthOfHost(state: state, s: s)
        }
    }
}

private struct HealthOfHost: View {
    let state: AppState
    let s: HostSetup
    @State private var report: Result<ShellReport, Error>?
    @State private var again = 0

    init(state: AppState, s: HostSetup) {
        self.state = state
        self.s = s
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            ToolsNotice(state: state, setup: s)
            HealthPage(report: report, onPlugin: { show($0) }, onAgain: { again += 1 }, onReload: { state.reloadShells(s.hostId) })
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .task(id: "\(s.hostId) \(again)") { look() }
        // Once everything is there, it looks again.
        .onChange(of: state.fitting == nil) {
            if state.fitting == nil && report != nil { again += 1 }
        }
    }

    private func look() {
        report = nil
        let host = s.hostId
        state.run({ [core = state.core] in try core.app.shellReport(host: host) }, done: { report = .success($0) }, failed: { report = .failure($0) })
    }

    private func show(_ part: ShellPart) {
        guard let id = part.plugin else { return }
        state.go(s.plugins.contains { $0.id == id } ? .plugin(id) : .installPlugin(id))
    }
}

struct HealthPage: View {
    let report: Result<ShellReport, Error>?
    var onPlugin: (ShellPart) -> Void = { _ in }
    var onAgain: () -> Void = {}
    var onReload: () -> Void = {}

    var body: some View {
        switch report {
        case nil:
            Waiting(what: "Starting a shell to look at it")
        case .failure(let error)?:
            EmptyNote(.circleX, "The check didn't work", error.words) {
                QuietButton("Try again", .refresh, action: onAgain)
            }
        case .success(let r)?:
            verdict(r)
            parts(r)
            buttons
        }
    }

    @ViewBuilder private func verdict(_ r: ShellReport) -> some View {
        // What's missing has its own notice.
        let missing = r.parts.contains { $0.state == .missing }
        if r.problems.isEmpty && !missing {
            NoticeCard(goatty.successTone, "Everything works", r.startsInMs.map { "A new shell is ready in \($0) ms." }, icon: .circleCheck)
        } else {
            ForEach(r.problems.indices, id: \.self) { i in NoticeCard(goatty.warningTone, r.problems[i], icon: .triangleAlert) }
            if let ms = r.startsInMs { BodyText("A new shell is ready in \(ms) ms.", goatty.muted.c) }
        }
    }

    private func parts(_ r: ShellReport) -> some View {
        RowGroup {
            Item("Shell", r.shell, icon: .shell, detailLines: 1)
            ForEach(r.parts.indices, id: \.self) { i in part(r.parts[i]) }
        }
    }

    private func part(_ p: ShellPart) -> some View {
        let sign: (Icon, Color) = switch p.state {
        case .fine: (.circleCheck, goatty.success.c)
        case .optional: (.plus, goatty.faint.c)
        case .off: (.minus, goatty.faint.c)
        case .missing: (.triangleAlert, goatty.warning.c)
        }
        let leads = p.plugin != nil && p.state != .fine
        let tap: (() -> Void)? = leads ? { onPlugin(p) } : nil
        return Item(p.name, p.detail.isEmpty ? nil : p.detail, icon: sign.0, iconTint: sign.1, onClick: tap)
            .trailing { if leads { Leads() } }
    }

    /// Below each other where the text is large.
    private var buttons: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 8) { both }
            VStack(alignment: .leading, spacing: 8) { both }
        }
    }

    @ViewBuilder private var both: some View {
        QuietButton("Check again", .stethoscope, action: onAgain)
        QuietButton("Reload shells", .refresh, action: onReload)
    }
}

/// Which coding agents tell goatty what conversation they have in a tab.
struct AgentHooksScreen: View {
    let state: AppState

    var body: some View {
        HostPage(state: state, title: "Agent hooks", inner: true, one: true) { s in
            HooksOfHost(state: state, host: s.hostId)
        }
    }
}

private struct HooksOfHost: View {
    let state: AppState
    let host: String
    @State private var all: Result<[AgentHook], Error>?

    init(state: AppState, host: String) {
        self.state = state
        self.host = host
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            AgentHooksPage(all: all, onSwitch: { turn($0, $1) })
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .task(id: host) {
            state.run({ [core = state.core, host] in try core.app.agentHooks(host: host) }, done: { all = .success($0) }, failed: { all = .failure($0) })
        }
    }

    private func turn(_ hook: AgentHook, _ on: Bool) {
        let agent = hook.agent
        state.run({ [core = state.core, host] in try core.app.setAgentHook(host: host, agent: agent, on: on) }, done: { all = .success($0) })
    }
}

struct AgentHooksPage: View {
    let all: Result<[AgentHook], Error>?
    var onSwitch: (AgentHook, Bool) -> Void = { _, _ in }

    var body: some View {
        switch all {
        case nil:
            Waiting(what: "Looking for coding agents")
        case .failure(let error)?:
            EmptyNote(.circleX, "That didn't work", error.words)
        case .success(let list)?:
            if list.isEmpty {
                EmptyNote(.bot, "No coding agent there", "Claude Code, Codex, Copilot CLI, Antigravity and OpenCode show up here once they're set up.")
            } else {
                hooks(list)
            }
        }
    }

    @ViewBuilder private func hooks(_ list: [AgentHook]) -> some View {
        BodyText("An agent with a hook tells goatty which conversation it has in a tab. After a reboot exactly that one continues.", goatty.muted.c)
        RowGroup {
            ForEach(list, id: \.agent) { h in
                SwitchItem(h.name, h.problem ?? h.note ?? h.file, on: h.on, enabled: h.problem == nil) { onSwitch(h, $0) }
            }
        }
        ForEach(list.filter { $0.outdated }, id: \.agent) { h in
            NoticeCard(goatty.warningTone, "\(h.name) uses an older goattyd", icon: .triangleAlert) {
                QuietButton("Update its hook", .refresh) { onSwitch(h, true) }
            }
        }
    }
}

struct VersionsScreen: View {
    let state: AppState

    var body: some View {
        HostPage(state: state, title: "Earlier versions", one: true) { s in
            VersionsOfHost(state: state, s: s)
        }
    }
}

private struct VersionsOfHost: View {
    let state: AppState
    let s: HostSetup
    @State private var all: Result<[Generation], Error>?
    @State private var asking: Generation?
    @State private var round = 0

    init(state: AppState, s: HostSetup) {
        self.state = state
        self.s = s
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            VersionsPage(all: all) { asking = $0 }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .task(id: "\(s.hostId) \(s.saving) \(round)") { look() }
        .ask(of: $asking) { g in question(g) }
    }

    private func look() {
        let host = s.hostId
        state.run({ [core = state.core] in try core.app.generations(host: host) }, done: { all = .success($0) }, failed: { all = .failure($0) })
    }

    private func question(_ g: Generation) -> some View {
        Ask("Go back to this version?", confirm: "Go back", onConfirm: { back(to: g.number) }, onDismiss: { asking = nil }) {
            BodyText("Settings, plugins and aliases of the shell become what they were then: \(ago(g.created).lowercased()). Nothing newer is lost: it stays in this list.")
            if shared { BodyText("Only this host goes back. The others keep what they have.") }
        }
    }

    private var shared: Bool {
        if case .all = s.reach { return true }
        return s.reach == .here
    }

    private func back(to number: UInt32) {
        asking = nil
        let host = s.hostId
        state.edit({ [core = state.core] in try core.app.rollBack(host: host, generation: number) }, done: {
            round += 1
            state.say("New shells use that version")
        })
    }
}

struct VersionsPage: View {
    let all: Result<[Generation], Error>?
    var onPick: (Generation) -> Void = { _ in }

    var body: some View {
        switch all {
        case nil:
            Waiting(what: "Looking")
        case .failure(let error)?:
            EmptyNote(.circleX, "Couldn't read them", error.words)
        case .success(let list)?:
            if list.isEmpty {
                EmptyNote(.history, "No versions yet", "Every change to the shell's settings leaves one.")
            } else {
                versions(list.sorted { $0.number > $1.number })
            }
        }
    }

    private func versions(_ list: [Generation]) -> some View {
        RowGroup {
            ForEach(list, id: \.number) { g in row(g) }
        }
    }

    private func row(_ g: Generation) -> some View {
        let tap: (() -> Void)? = g.active ? nil : { onPick(g) }
        return Item(title(g), ago(g.created), onClick: tap)
            .trailing {
                if g.active { Pill("In use", goatty.accentTone) } else { Leads() }
            }
    }

    private func title(_ g: Generation) -> String {
        if let name = g.name { return name }
        let changes = g.changes.joined(separator: ", ")
        if changes.isEmpty { return "Version \(g.number)" }
        return changes.prefix(1).uppercased() + changes.dropFirst()
    }
}
