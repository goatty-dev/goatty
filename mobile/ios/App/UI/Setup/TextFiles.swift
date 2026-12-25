import SwiftUI
import UniformTypeIdentifiers

private let MOST_TEXT = 4 * 1024 * 1024

extension View {
    /// Lets the user pick a file while `open`, and reads it. Each view has
    /// room for one of these.
    func openTextFile(_ open: Binding<Bool>, then: @escaping @MainActor (Result<(name: String, text: String), Error>) -> Void) -> some View {
        fileImporter(isPresented: open, allowedContentTypes: [.item]) { picked in
            Task { @MainActor in
                let read = await offMain { Result { try readTextFile(picked.get()) } }
                then(read)
            }
        }
    }

    /// Saves a text where the user wants it, as soon as there is one. Each view
    /// has room for one of these.
    func saveTextFile(_ text: Binding<String?>, name: String, done: @escaping @MainActor (Result<Void, Error>) -> Void = { _ in }) -> some View {
        let open = Binding<Bool>(get: { text.wrappedValue != nil }, set: { if !$0 { text.wrappedValue = nil } })
        let document = text.wrappedValue.map { SavedText(text: $0) }
        return fileExporter(isPresented: open, document: document, contentType: .data, defaultFilename: name) { saved in
            done(saved.map { _ in () })
        }
    }
}

/// What's in a file somebody picked, and what it's called.
func readTextFile(_ url: URL) throws -> (name: String, text: String) {
    let scoped = url.startAccessingSecurityScopedResource()
    defer { if scoped { url.stopAccessingSecurityScopedResource() } }
    let file = try FileHandle(forReadingFrom: url)
    defer { try? file.close() }
    var bytes = Data()
    // A file from a cloud may come in pieces.
    while bytes.count <= MOST_TEXT, let more = try file.read(upToCount: MOST_TEXT + 1 - bytes.count), !more.isEmpty {
        bytes.append(more)
    }
    guard bytes.count <= MOST_TEXT else { throw CoreError.Failed(why: "This file is too large.") }
    return (url.lastPathComponent, String(decoding: bytes, as: UTF8.self))
}

private struct SavedText: FileDocument {
    static var readableContentTypes: [UTType] { [.data] }
    let text: String

    init(text: String) { self.text = text }

    init(configuration: ReadConfiguration) throws {
        text = String(decoding: configuration.file.regularFileContents ?? Data(), as: UTF8.self)
    }

    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper { FileWrapper(regularFileWithContents: Data(text.utf8)) }
}
