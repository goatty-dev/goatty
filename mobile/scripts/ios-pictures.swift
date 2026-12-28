// Draws pictures an asset catalogue doesn't take (WebP, and an app icon as
// SVG) as PNG: ios-pictures.swift <from> <to> <size> …
import AppKit

let args = Array(CommandLine.arguments.dropFirst())
for i in stride(from: 0, to: args.count, by: 3) {
    guard let picture = NSImage(contentsOfFile: args[i]), let size = Int(args[i + 2]) else { fatalError("can't read \(args[i])") }
    // App icons mustn't have transparency.
    let opaque = args[i].hasSuffix(".svg")
    let context = CGContext(
        data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB)!,
        bitmapInfo: (opaque ? CGImageAlphaInfo.noneSkipLast : .premultipliedLast).rawValue)!
    context.interpolationQuality = .high
    NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: false)
    picture.draw(in: NSRect(x: 0, y: 0, width: size, height: size))
    let png = NSBitmapImageRep(cgImage: context.makeImage()!).representation(using: .png, properties: [:])!
    try png.write(to: URL(fileURLWithPath: args[i + 1]))
}
