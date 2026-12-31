import SwiftUI

/// One code that lets a new device into several hosts.
struct ShareHostsScreen: View {
    let state: AppState
    @State private var hosts: [SharableHost]?
    @State private var chosen: [String] = []
    @State private var code: SharedCode?
    @State private var busy = false

    init(state: AppState) { self.state = state }

    private var connected: Set<String> { Set(state.core.hosts.filter { $0.phase == .connected }.map(\.host.id)) }

    var body: some View {
        ShareHostsPage(
            hosts: hosts, chosen: Set(chosen), code: code, busy: busy,
            onChoose: { id, on in if on { chosen.append(id) } else { chosen.removeAll { $0 == id } } },
            onShow: { show() },
            onCopy: {
                copy($0)
                state.say("Copied")
            },
            onStop: { stop() },
            onBack: {
                if code != nil { stop() }
                state.back()
            }
        )
        .task(id: connected) { await load() }
    }

    private func load() async {
        let now = await offMain { [core = state.core] in core.app.sharableHosts() }
        if Task.isCancelled { return }
        // Those that just came are meant too, until something was left out.
        let before = (hosts ?? []).filter(\.allowed).map(\.id)
        let all = before.allSatisfy { chosen.contains($0) }
        let allowed = now.filter(\.allowed).map(\.id)
        hosts = now
        chosen.removeAll { !allowed.contains($0) }
        if all {
            for id in allowed where !chosen.contains(id) && chosen.count < Int(maxSharedHosts()) { chosen.append(id) }
        }
    }

    private func show() {
        busy = true
        state.run({ [core = state.core, ids = chosen] in try core.app.shareHosts(ids: ids) }, done: { shared in
            busy = false
            code = shared
        }, failed: { e in
            busy = false
            state.say(e.words)
        })
    }

    private func stop() {
        code = nil
        state.run { [core = state.core, ids = chosen] in core.app.stopSharing(ids: ids) }
    }
}

struct ShareHostsPage: View {
    let hosts: [SharableHost]?
    let chosen: Set<String>
    var code: SharedCode?
    var busy = false
    var onChoose: (String, Bool) -> Void = { _, _ in }
    var onShow: () -> Void = {}
    var onCopy: (String) -> Void = { _ in }
    var onStop: () -> Void = {}
    var onBack: () -> Void = {}

    private var full: Bool { chosen.count >= Int(maxSharedHosts()) }

    var body: some View {
        let some = hosts?.contains { $0.allowed } ?? false
        Page("Add a device", onBack: onBack) { content }
            .bottom(code == nil && some) { PrimaryButton("Show the code", .qrCode, wide: true, enabled: !chosen.isEmpty, busy: busy, action: onShow) }
    }

    @ViewBuilder private var content: some View {
        if let code {
            shown(code)
        } else if let hosts, hosts.isEmpty {
            EmptyNote(.qrCode, "No host is connected", "Connect to the hosts the new device should open, then come back.") { EmptyView() }
        } else if let hosts {
            BodyText("Choose what the new phone or computer may open. It then gets one code for all of them.", goatty.muted.c)
            RowGroup {
                ForEach(hosts, id: \.id) { h in row(h) }
            }
            if full { BodyText("One code holds up to \(Int(maxSharedHosts())) hosts.", goatty.muted.c) }
        } else {
            HStack(spacing: 12) {
                Spinner()
                BodyText("Asking your hosts", goatty.muted.c)
            }
        }
    }

    private func row(_ h: SharableHost) -> some View {
        let on = chosen.contains(h.id)
        return SwitchItem(h.name, h.note, on: on, icon: hostIcon(h.icon), enabled: h.allowed && !busy && (on || !full)) { onChoose(h.id, $0) }
    }

    @ViewBuilder private func shown(_ code: SharedCode) -> some View {
        SectionTitle("Scan this with the other device")
        Qr(text: code.text, what: "The pairing codes as a QR code")
        BodyText("Pairs it with \(code.names.joined(separator: ", ")).", align: .center)
        BodyText("Works once, for a few minutes. Show it only to a device you trust.", goatty.muted.c, align: .center)
        ForEach(code.failed, id: \.self) { f in NoticeCard(goatty.warningTone, "One is missing", f, icon: .triangleAlert) }
        HStack(spacing: 8) {
            QuietButton("Stop", .x, wide: true, action: onStop)
            QuietButton("Copy the code", .copy, wide: true) { onCopy(code.text) }
        }
    }
}
