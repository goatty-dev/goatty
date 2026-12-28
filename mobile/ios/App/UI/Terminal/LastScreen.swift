import CryptoKit
import UIKit

// A picture of the terminal, encrypted, for the moment before the next start is connected.

private let NAME = "last-screen"
private var file: URL { URL.cachesDirectory.appendingPathComponent(NAME) }

@MainActor func keepLastScreen(_ core: Core, _ terminal: TerminalState) {
    let views = terminal.surfaces.compactMap(\.view).filter { $0.window != nil && $0.bounds.width > 0 && $0.bounds.height > 0 }
    let all = views.compactMap { v in v.picture().map { (UIImage(cgImage: $0, scale: v.density, orientation: .up), v.convert(v.bounds, to: nil)) } }
    guard let first = all.first else { return }
    let whole = all.dropFirst().reduce(first.1) { $0.union($1.1) }
    let format = UIGraphicsImageRendererFormat()
    format.scale = first.0.scale
    format.opaque = true
    let picture = UIGraphicsImageRenderer(size: whole.size, format: format).image { _ in
        for (image, at) in all { image.draw(at: CGPoint(x: at.minX - whole.minX, y: at.minY - whole.minY)) }
    }
    let task = UIApplication.shared.beginBackgroundTask()
    DispatchQueue.global(qos: .userInitiated).async {
        do {
            let key = SymmetricKey(size: .bits256)
            if let data = picture.pngData(), let sealed = try AES.GCM.seal(data, using: key).combined {
                try core.vault.put(NAME, key.withUnsafeBytes { Data($0) })
                try sealed.write(to: file, options: [.atomic, .completeFileProtectionUnlessOpen])
            }
        } catch { appLog.warning("last screen: \(error)") }
        DispatchQueue.main.async { UIApplication.shared.endBackgroundTask(task) }
    }
}

@MainActor func forgetLastScreen(_ core: Core) {
    DispatchQueue.global(qos: .utility).async {
        try? FileManager.default.removeItem(at: file)
        core.vault.delete(NAME)
    }
}

/// Reads from the disk.
func lastScreen(_ core: Core) -> UIImage? {
    guard let sealed = try? Data(contentsOf: file), let key = try? core.vault.get(NAME),
          let box = try? AES.GCM.SealedBox(combined: sealed), let data = try? AES.GCM.open(box, using: SymmetricKey(data: key)) else { return nil }
    return UIImage(data: data, scale: UITraitCollection.current.displayScale)
}
