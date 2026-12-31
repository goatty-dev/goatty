import SwiftUI

/// One of the icons a host can have, by the name every goatty knows it by.
func hostIcon(_ name: String) -> Icon { Icon(rawValue: "ic_" + name.replacingOccurrences(of: "-", with: "_")) ?? .monitor }

/// How a host looks and what this phone may do there. `fresh`: right after pairing.
struct NextStepsScreen: View {
    let state: AppState
    private let opened: String
    private let fresh: Bool
    @State private var access: HostTailscale?
    @State private var busy = false

    init(state: AppState, id: String, fresh: Bool) {
        self.state = state
        opened = id
        self.fresh = fresh
    }

    private var id: String { state.core.hosts.of(opened)?.host.id ?? opened }

    var body: some View {
        if let view = state.core.hosts.of(opened) {
            page(view)
        } else {
            Color.clear.onChange(of: state.top, initial: true) {
                if state.top == .nextSteps(opened, fresh: fresh) { state.back() }
            }
        }
    }

    private func page(_ view: HostView) -> some View {
        let asks = view.phase == .connected && view.host.way != .shell && id != DEMO
        return NextStepsPage(
            view: view, name: state.core.hosts.nameOf(view.host), fresh: fresh, access: access, busy: busy,
            onIcon: { icon in
                state.run { [core = state.core, id = id] in
                    try core.app.setHostIcon(id: id, icon: icon)
                    core.reread(.hosts)
                }
            },
            onColor: { color in
                state.run { [core = state.core, id = id] in
                    try core.app.setHostColor(id: id, ansi: color)
                    core.reread(.hosts)
                }
            },
            onShare: { key, on in share(key, on) },
            onUpdate: { state.run { [core = state.core, id = id] in core.app.installDaemon(id: id, endSessions: false) } },
            onDone: { if fresh { state.replace(.host(opened)) } else { state.back() } },
            onBack: { state.back() }
        )
        .task(id: asks) {
            guard asks else { return }
            let answer = await offMain { [core = state.core, id = id] in try? core.app.hostTailscale(host: id) }
            if !Task.isCancelled, let answer { access = answer }
        }
    }

    private func share(_ key: String, _ on: Bool) {
        busy = true
        state.run({ [core = state.core, id = id] in try core.app.letShare(host: id, key: key, share: on) }, done: { now in
            busy = false
            access = now
        }, failed: { e in
            busy = false
            state.say(e.words)
        })
    }
}

struct NextStepsPage: View {
    let view: HostView
    let name: String
    var fresh = false
    var access: HostTailscale?
    var busy = false
    var onIcon: (String?) -> Void = { _ in }
    var onColor: (UInt8?) -> Void = { _ in }
    /// Whether this phone, by its key there, may add other devices.
    var onShare: (String, Bool) -> Void = { _, _ in }
    var onUpdate: () -> Void = {}
    var onDone: () -> Void = {}
    var onBack: () -> Void = {}

    var body: some View {
        Page(fresh ? "Paired with \(name)" : name, onBack: onBack) {
            if fresh { BodyText("You can change all of this later on the host's page.", goatty.muted.c) }
            SectionTitle("Icon")
            look { icons }
            SectionTitle("Color")
            look { colors }
            BodyText("Every goatty that knows \(name) shows it like this.", goatty.muted.c)
            sharing
            update
        }
        .bottom(fresh) { PrimaryButton("Done", .check, wide: true, action: onDone) }
    }

    private func look(@ViewBuilder _ content: () -> some View) -> some View {
        VStack(spacing: 12, content: content).padding(12).frame(maxWidth: .infinity)
            .background(goatty.card.c, in: .rect(cornerRadius: 18, style: .continuous))
    }

    @ViewBuilder private var icons: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 48), spacing: 4)], spacing: 4) {
            ForEach(hostIcons(), id: \.name) { icon in choice(icon) }
        }
        if view.iconChosen {
            QuietButton("Use the icon of its system", .rotateCcw, wide: true) { onIcon(nil) }
        }
    }

    private func choice(_ icon: HostIcon) -> some View {
        let on = view.icon == icon.name
        return Button { onIcon(icon.name) } label: {
            Glyph(hostIcon(icon.name), size: 22, tint: on ? goatty.accentText.c : goatty.text.c)
                .frame(width: 48, height: 48)
                .background(on ? goatty.accentSoft.c : .clear, in: .rect(cornerRadius: 14, style: .continuous))
                .contentShape(.rect)
        }
        .buttonStyle(.plain).accessibilityLabel(icon.label).accessibilityAddTraits(on ? .isSelected : [])
    }

    @ViewBuilder private var colors: some View {
        VStack(spacing: 0) {
            ForEach([1, 9], id: \.self) { (first: Int) in
                HStack(spacing: 0) {
                    ForEach(first..<(first + 6), id: \.self) { (c: Int) in
                        swatch(c)
                        if c < first + 5 { Spacer(minLength: 0) }
                    }
                }
            }
        }
        QuietButton("Pick one for me", .palette, wide: true) { onColor(nil) }
    }

    private func swatch(_ c: Int) -> some View {
        let color: UInt32 = goatty.terminal.indices.contains(c) ? goatty.terminal[c] : 0
        let mine: UInt32 = view.color
        let on = color == mine
        let names = ["Red", "Green", "Yellow", "Blue", "Magenta", "Cyan"]
        let label = c < 9 ? names[c - 1] : "Bright " + names[c - 9].lowercased()
        return Button { onColor(UInt8(c)) } label: {
            Circle().fill(color.c).padding(6).frame(width: 48, height: 48)
                .overlay { if on { Glyph(.check, size: 18, tint: goatty.bg.c) } }
                .contentShape(.circle)
        }
        .buttonStyle(.plain).accessibilityLabel(label).accessibilityAddTraits(on ? .isSelected : [])
    }

    private func detail(_ access: HostTailscale) -> String {
        if !access.knowsAccess { return "Update goatty there to choose this" }
        if access.mayAllowItself { return "It can then show codes that let them open \(name)" }
        if access.mayShare { return "Only \(name) itself can change this" }
        return "Allow it on \(name), in its settings under Network"
    }

    @ViewBuilder private var sharing: some View {
        if let access, let me = access.devices.first(where: { $0.thisPhone }) {
            SectionTitle("Access")
            RowGroup {
                SwitchItem("Add other devices from this phone", detail(access), on: access.mayShare, icon: .qrCode, enabled: access.mayAllowItself && !busy) { on in
                    onShare(me.key, on)
                }
            }
        }
    }

    @ViewBuilder private var update: some View {
        if case .installing(let step, _, _) = view.phase {
            RowGroup { Item(step.words(), icon: .download) }
        } else if view.phase == .connected && view.updateAvailable {
            SectionTitle("Update")
            NoticeCard(goatty.accentTone, "Update goattyd on \(name)?", "This app has a newer version. Your sessions keep running.", icon: .download) {
                QuietButton("Update", .download, action: onUpdate)
            }
        }
    }
}

/// After a code for several hosts: those that are paired now, and what went wrong.
struct PairedScreen: View {
    let state: AppState
    let ids: [String]
    let problems: [String]

    var body: some View {
        let hosts = state.core.hosts
        PairedPage(
            hosts: ids.compactMap { hosts.of($0) }, name: { hosts.nameOf($0.host) }, problems: problems,
            onHost: { state.go(.nextSteps($0.host.id, fresh: false)) }, onDone: { state.replace(.hosts) }, onBack: { state.back() }
        )
    }
}

struct PairedPage: View {
    let hosts: [HostView]
    let name: (HostView) -> String
    let problems: [String]
    var onHost: (HostView) -> Void = { _ in }
    var onDone: () -> Void = {}
    var onBack: () -> Void = {}

    private var title: String {
        if hosts.count == 1 { return "Paired with \(name(hosts[0]))" }
        return "Paired with \(hosts.count) hosts"
    }

    var body: some View {
        Page(title, onBack: onBack) {
            ForEach(problems, id: \.self) { p in NoticeCard(goatty.warningTone, "One didn't work", p, icon: .triangleAlert) }
            SectionTitle("Look and access")
            RowGroup {
                ForEach(hosts) { h in
                    Item(name(h), h.words(), detailLines: 1, onClick: { onHost(h) })
                        .leading { HostTile(host: h) }
                        .trailing { Leads() }
                }
            }
        }
        .bottom { PrimaryButton("Done", .check, wide: true, action: onDone) }
    }
}
