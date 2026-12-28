import SwiftUI
import UniformTypeIdentifiers

@MainActor
struct ThemesScreen: View {
    let state: AppState
    @State private var round = 0
    @State private var themes: [ThemeChoice] = []
    @State private var picking = false

    init(state: AppState) { self.state = state }

    var body: some View {
        ThemesPage(
            s: state.core.settings, themes: themes,
            onBack: { state.back() },
            onEdit: { state.go(.editTheme($0)) },
            onImport: { picking = true },
            onChange: { f in state.run({ [core = state.core] in core.change(f) }) }
        )
        // A theme may have been changed on the way back to here.
        .onChange(of: state.top, initial: true) { round += 1 }
        .task(id: round) { themes = await offMain { [core = state.core] in core.app.themes() } }
        .fileImporter(isPresented: $picking, allowedContentTypes: [.data]) { result in
            switch result {
            case .success(let url): add(url)
            case .failure(let error): state.say(error.words)
            }
        }
    }

    private func add(_ url: URL) {
        state.run({ [core = state.core] () throws -> [String] in
            let file = try readTextFile(url)
            let ids = try core.app.importThemes(text: file.text, name: (file.name as NSString).deletingPathExtension)
            core.reread(.settings)
            return ids
        }, done: { ids in
            round += 1
            state.say(ids.count == 1 ? "Added 1 theme" : "Added \(ids.count) themes")
        })
    }
}

@MainActor
struct ThemesPage: View {
    let s: Settings
    let themes: [ThemeChoice]
    let onBack: () -> Void
    let onEdit: (String) -> Void
    let onImport: () -> Void
    let onChange: (@escaping (inout Settings) -> Void) -> Void
    /// With "follow the phone" there are two to choose.
    @State private var slot: Int
    @State private var menu = false

    init(
        s: Settings, themes: [ThemeChoice], onBack: @escaping () -> Void = {}, onEdit: @escaping (String) -> Void = { _ in },
        onImport: @escaping () -> Void = {}, onChange: @escaping (@escaping (inout Settings) -> Void) -> Void = { _ in }
    ) {
        self.s = s
        self.themes = themes
        self.onBack = onBack
        self.onEdit = onEdit
        self.onImport = onImport
        self.onChange = onChange
        _slot = State(initialValue: s.followSystem ? 1 : 0)
    }

    private var chosen: String {
        if !s.followSystem { return s.theme }
        return slot == 2 ? s.themeLight : s.themeDark
    }

    private var groups: [(String, [ThemeChoice])] {
        let own = themes.filter { $0.own }
        let goattys = themes.filter { !$0.own }
        let dark = ("Dark", goattys.filter { $0.dark })
        let light = ("Light", goattys.filter { !$0.dark })
        let rest = slot == 2 ? [light, dark] : [dark, light]
        return ([("Yours", own)] + rest).filter { !$0.1.isEmpty }
    }

    var body: some View {
        Page("Theme", onBack: onBack) {
            follow
            let shown = groups
            ForEach(shown.indices, id: \.self) { i in
                SectionTitle(shown[i].0)
                swatches(shown[i].1)
            }
        }
        .actions {
            IconAction(.ellipsis, "More", tint: goatty.text.c) { menu = true }
                .dropdown($menu) {
                    MenuItem("Change its colors", .pencil) { onEdit(chosen) }
                    MenuItem("Add one from a file", .download) { onImport() }
                }
        }
    }

    private var follow: some View {
        RowGroup {
            SwitchItem("Follow the phone", "Dark at night, light by day", on: s.followSystem) { on in
                slot = on ? 1 : 0
                onChange { $0.followSystem = on }
            }
            if s.followSystem {
                ChoiceItem("Dark", name(s.themeDark), selected: slot == 1) { slot = 1 }
                ChoiceItem("Light", name(s.themeLight), selected: slot == 2) { slot = 2 }
            }
        }
    }

    private func name(_ id: String) -> String { themes.first { $0.id == id }?.name ?? id }

    private func swatches(_ list: [ThemeChoice]) -> some View {
        LazyVGrid(columns: [GridItem(.flexible(), spacing: 12), GridItem(.flexible(), spacing: 12)], spacing: 12) {
            ForEach(list, id: \.id) { t in
                Swatch(t: t, on: t.id == chosen) { pick(t) }
            }
        }
    }

    private func pick(_ t: ThemeChoice) {
        let follow = s.followSystem
        let which = slot
        onChange { settings in
            if !follow {
                settings.theme = t.id
            } else if which == 2 {
                settings.themeLight = t.id
            } else {
                settings.themeDark = t.id
            }
        }
    }
}

@MainActor
private struct Swatch: View {
    let t: ThemeChoice
    let on: Bool
    let onClick: () -> Void

    var body: some View {
        Button(action: onClick) {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 0) {
                    Text(t.name).style(.labelLarge, t.foreground.c).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                    if on { Glyph(.check, "Chosen", size: 16, tint: t.accent.c) }
                }
                Text(verbatim: "~/code $ make").font(.custom("JetBrainsMonoNF-Regular", size: 11)).foregroundStyle(t.foreground.c).lineLimit(1)
                HStack(spacing: 4) {
                    ForEach(1..<7, id: \.self) { i in
                        RoundedRectangle(cornerRadius: Round.extraSmall).fill(color(i)).frame(maxWidth: .infinity).frame(height: 10)
                    }
                }
            }
            .padding(12).frame(maxWidth: .infinity, alignment: .leading)
            .background(t.background.c, in: .round(Round.medium))
            .overlay { RoundedRectangle(cornerRadius: Round.medium, style: .continuous).strokeBorder(on ? goatty.accent.c : goatty.border.c, lineWidth: on ? 2 : 1) }
            .contentShape(.round(Round.medium))
        }
        .buttonStyle(.plain).accessibilityHint("Use this theme").accessibilityAddTraits(on ? .isSelected : [])
    }

    private func color(_ i: Int) -> Color { t.ansi.indices.contains(i) ? t.ansi[i].c : t.foreground.c }
}
