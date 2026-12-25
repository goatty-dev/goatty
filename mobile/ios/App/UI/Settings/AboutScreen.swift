import SwiftUI

/// The licence texts, at the top level of the app.
private let LICENCES = ["Icons.txt", "Inter-OFL.txt", "JetBrainsMono-OFL.txt", "Rust-libraries.txt"]

private func licenceName(_ file: String) -> String {
    var name = (file as NSString).deletingPathExtension
    if let cut = name.range(of: "-OFL") { name = String(name[..<cut.lowerBound]) }
    return name.replacingOccurrences(of: "-", with: " ")
}

private func paragraphs(_ file: String) -> [String] {
    guard let url = Bundle.main.url(forResource: file, withExtension: nil), let text = try? String(contentsOf: url, encoding: .utf8) else { return [] }
    return text.components(separatedBy: "\n\n")
}

@MainActor
struct AboutScreen: View {
    let state: AppState
    @State private var licence: String?
    @State private var text: [String] = []

    init(state: AppState) { self.state = state }

    var body: some View {
        if let open = licence {
            reading(open).wayBack { licence = nil }
        } else {
            about
        }
    }

    private func reading(_ file: String) -> some View {
        Page(licenceName(file), onBack: { licence = nil }, scroll: false) {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 10) {
                    ForEach(text.indices, id: \.self) { i in
                        Text(verbatim: text[i]).style(.bodySmall, goatty.text.c).frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
        }
        .task(id: file) {
            text = []
            text = await offMain { paragraphs(file) }
        }
    }

    private var about: some View {
        Page("About", onBack: { state.back() }) {
            VStack(spacing: 10) {
                Logo(size: 84)
                Wordmark()
                BodyText("Version \(appVersion)", goatty.muted.c)
            }
            .frame(maxWidth: .infinity).padding(.vertical, 16)
            RowGroup {
                Item("Source code", "github.com/goatty-dev", icon: .code, onClick: {
                    openWeb("https://github.com/goatty-dev") { state.say("The phone can't open the page.") }
                })
            }
            SectionTitle("Licences")
            RowGroup {
                ForEach(LICENCES, id: \.self) { f in
                    Item(licenceName(f), icon: .fileText, onClick: { licence = f }).trailing { Leads() }
                }
            }
        }
    }
}
