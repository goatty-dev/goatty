import SwiftUI

extension PluginCard {
    /// Comes with goatty and is on, but the host doesn't have what it uses yet. goatty can put it there.
    var unfitted: Bool { builtin && !missing.isEmpty }
}

/// `fzf`, `fzf and Starship`, `fzf, Starship and 3 more`.
func names(_ all: [String]) -> String {
    if all.count <= 1 { return all.first ?? "" }
    if all.count <= 3 { return all.dropLast().joined(separator: ", ") + " and " + all[all.count - 1] }
    return all.prefix(2).joined(separator: ", ") + " and \(all.count - 2) more"
}

/// Offers to complete goatty's shell on a host, shows how far it is, and is nothing where nothing's missing.
struct ToolsNotice: View {
    let state: AppState
    let setup: HostSetup
    var onLater: (() -> Void)? = nil

    private var host: String {
        let all = state.core.hosts
        guard let found = all.first(where: { $0.host.id == setup.hostId }) else { return "this host" }
        return all.nameOf(found.host)
    }

    var body: some View {
        let plugins = setup.plugins.filter { $0.unfitted && $0.enabled }
        let fitting = state.fitting?.host == setup.hostId ? state.fitting : nil
        ToolsNoticeCard(missing: plugins.map { $0.name }, host: host, fitting: fitting, failed: state.unfit[setup.hostId], onLater: onLater) {
            state.installTools(setup.hostId, plugins)
        }
    }
}

/// The same, told all it shows.
struct ToolsNoticeCard: View {
    let missing: [String]
    let host: String
    let fitting: Fitting?
    let failed: String?
    var onLater: (() -> Void)? = nil
    let onInstall: () -> Void

    var body: some View {
        if let fitting {
            NoticeCard(goatty.accentTone, "Installing \(fitting.names[fitting.at])", fitting.names.count > 1 ? "\(fitting.at + 1) of \(fitting.names.count)" : nil, icon: .download) {
                ProgressView().progressViewStyle(.linear).tint(goatty.accent.c).frame(maxWidth: .infinity).padding(.vertical, 8)
            }
        } else if !missing.isEmpty {
            offer
        }
    }

    @ViewBuilder private var offer: some View {
        if let failed {
            NoticeCard(goatty.warningTone, "Couldn't install \(names(missing))", failed, icon: .triangleAlert) {
                QuietButton("Try again", .refresh, action: onInstall)
            }
        } else {
            NoticeCard(goatty.accentTone, "Complete goatty's shell", "\(names(missing)) \(missing.count == 1 ? "isn't" : "aren't") on \(host) yet.", icon: .puzzle) {
                QuietButton("Install", .download, action: onInstall)
                if let onLater { QuietButton("Not now", .x, action: onLater) }
            }
        }
    }
}
