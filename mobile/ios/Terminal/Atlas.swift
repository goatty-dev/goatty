import GoattyFrames
import CoreText
import Metal
import UIKit

/// The GPU, and what all terminals draw with.
final class Gpu {
    static let shared = Gpu()
    let device: MTLDevice
    let queue: MTLCommandQueue
    let quads: MTLRenderPipelineState
    let pictures: MTLRenderPipelineState
    let empty: MTLTexture

    private init?() {
        guard let device = MTLCreateSystemDefaultDevice(), let queue = device.makeCommandQueue() else { return nil }
        self.device = device
        self.queue = queue
        do {
            // Compiled here: nobody building the app needs Metal's own tools for it.
            let library = try device.makeLibrary(source: Self.source, options: nil)
            let make = { (vertex: String, fragment: String) in
                let d = MTLRenderPipelineDescriptor()
                d.vertexFunction = library.makeFunction(name: vertex)
                d.fragmentFunction = library.makeFunction(name: fragment)
                let c = d.colorAttachments[0]!
                c.pixelFormat = .bgra8Unorm
                c.isBlendingEnabled = true
                // Everything is premultiplied.
                (c.sourceRGBBlendFactor, c.sourceAlphaBlendFactor) = (.one, .one)
                (c.destinationRGBBlendFactor, c.destinationAlphaBlendFactor) = (.oneMinusSourceAlpha, .oneMinusSourceAlpha)
                return try device.makeRenderPipelineState(descriptor: d)
            }
            quads = try make("place", "shade")
            pictures = try make("place", "picture")
        } catch {
            appLog.error("Metal: \(error)")
            return nil
        }
        let d = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .bgra8Unorm, width: 1, height: 1, mipmapped: false)
        guard let empty = device.makeTexture(descriptor: d) else { return nil }
        self.empty = empty
    }

    private static let source = """
    #include <metal_stdlib>
    using namespace metal;

    struct Quad { packed_float4 place; packed_ushort4 from; uint color; uint kind; };
    struct Frame { float2 size; float2 origin; float scale; float pad; };
    struct Point { float4 position [[position]]; float2 at; float4 color [[flat]]; uint kind [[flat]]; };

    vertex Point place(uint v [[vertex_id]], uint i [[instance_id]], const device Quad *quads [[buffer(0)]], constant Frame &frame [[buffer(1)]]) {
        Quad q = quads[i];
        float2 corner = float2(v & 1, v >> 1);
        float4 at = float4(q.place);
        float2 pixel = frame.origin + (at.xy + corner * at.zw) * frame.scale;
        Point p;
        p.position = float4(pixel.x / frame.size.x * 2 - 1, 1 - pixel.y / frame.size.y * 2, 0, 1);
        float4 from = float4(ushort4(q.from));
        p.at = from.xy + corner * from.zw;
        p.color = float4((q.color >> 16) & 0xff, (q.color >> 8) & 0xff, q.color & 0xff, q.color >> 24) / 255.0;
        p.color.rgb *= p.color.a;
        p.kind = q.kind;
        return p;
    }

    constexpr sampler pixels(coord::pixel, filter::linear);
    constexpr sampler whole(coord::normalized, filter::linear, address::clamp_to_edge);

    fragment float4 shade(Point p [[stage_in]], texture2d<float> masks [[texture(0)]], texture2d<float> colors [[texture(1)]]) {
        if (p.kind == 0) return p.color;
        if (p.kind == 1) return p.color * masks.sample(pixels, p.at).r;
        return colors.sample(pixels, p.at) * p.color.a;
    }

    fragment float4 picture(Point p [[stage_in]], texture2d<float> image [[texture(0)]]) {
        return image.sample(whole, p.at / 65535.0) * p.color.a;
    }
    """
}

/// One rectangle on screen, as the shader reads it.
struct Quad {
    var x: Float
    var y: Float
    var width: Float
    var height: Float
    var fromX: UInt16 = 0
    var fromY: UInt16 = 0
    var fromWidth: UInt16 = 0
    var fromHeight: UInt16 = 0
    var color: UInt32
    var kind: UInt32 = solid

    static let solid: UInt32 = 0
    static let mask: UInt32 = 1
    static let colored: UInt32 = 2
}

/// Drawn characters, each once, for one font at one size. Terminals that look
/// the same share one.
final class Atlas {
    /// Where a drawn thing is, and how it lies to the point it's drawn at.
    struct Entry {
        var x: UInt16 = 0
        var y: UInt16 = 0
        var width: UInt16 = 0
        var height: UInt16 = 0
        var left: Float = 0
        var top: Float = 0
        var colored = false

        func quad(_ x: Float, _ y: Float, _ color: UInt32) -> Quad {
            Quad(x: x + left, y: y + top, width: Float(width), height: Float(height), fromX: self.x, fromY: self.y, fromWidth: width, fromHeight: height, color: colored ? color | 0xffffff : color, kind: colored ? Quad.colored : Quad.mask)
        }
    }

    private enum Key: Hashable {
        /// A glyph of the main font in a style.
        case glyph(CGGlyph, style: Int)
        /// A character by itself, which has to fit its cells.
        case cluster(String, style: Int, cells: Int, centered: Bool)
        case shape(UInt32)
        case wave
        case handle(Bool, Int)
    }

    /// Drawn anew because it was full: nothing of before is where it was.
    private(set) var generation = 0
    let metrics: Metrics
    private(set) var masks: MTLTexture
    private(set) var colors: MTLTexture
    private var entries: [Key: Entry] = [:]
    private var shapes: [UInt32: [(CGRect, Float)]] = [:]
    /// ASCII by style, found without looking at a string.
    private var ascii: [[CGGlyph]]
    private var shelves = [Shelves(size), Shelves(colorSize)]
    private let gpu: Gpu
    private static let size = 2048
    private static let colorSize = 1024

    /// Fills a square from the top, in rows.
    private struct Shelves {
        let size: Int
        var x = 0
        var y = 0
        var high = 0
        init(_ size: Int) { self.size = size }
        mutating func place(_ w: Int, _ h: Int) -> (Int, Int)? {
            // A pixel between two, or one would shine into the other.
            if x + w + 1 > size { (x, y, high) = (0, y + high + 1, 0) }
            guard y + h <= size, w < size else { return nil }
            defer {
                x += w + 1
                high = max(high, h)
            }
            return (x, y)
        }
    }

    private init?(_ gpu: Gpu, _ metrics: Metrics) {
        self.gpu = gpu
        self.metrics = metrics
        guard let masks = Self.texture(gpu, .r8Unorm, Self.size) else { return nil }
        self.masks = masks
        colors = gpu.empty
        ascii = metrics.faces.map { font in
            var characters = (UInt16(0)..<128).map { $0 }
            var glyphs = [CGGlyph](repeating: 0, count: 128)
            CTFontGetGlyphsForCharacters(font, &characters, &glyphs, 128)
            return glyphs
        }
    }

    private static func texture(_ gpu: Gpu, _ format: MTLPixelFormat, _ size: Int) -> MTLTexture? {
        let d = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: format, width: size, height: size, mipmapped: false)
        d.storageMode = .shared
        return gpu.device.makeTexture(descriptor: d)
    }

    // ---- shared ----

    /// The last few, so that going back to a size draws nothing again.
    private static var made: [Atlas] = []

    /// On the main thread.
    static func shared(_ fonts: FontSet, textSize: CGFloat, lineHeight: CGFloat, ligatures: Bool) -> Atlas? {
        let high = max(1, Int((textSize * lineHeight).rounded()))
        if let i = made.firstIndex(where: { $0.metrics.fonts === fonts && $0.metrics.textSize == textSize && $0.metrics.cellHeight == high && $0.metrics.ligatures == ligatures }) {
            let found = made.remove(at: i)
            made.append(found)
            return found
        }
        guard let gpu = Gpu.shared, let new = Atlas(gpu, Metrics(fonts, textSize: textSize, lineHeight: lineHeight, ligatures: ligatures)) else { return nil }
        made.append(new)
        if made.count > 3 { made.removeFirst() }
        return new
    }

    /// The phone is short of memory: only what's on screen stays.
    static func trim() { made.removeAll() }

    // ---- drawing ----

    func letter(_ c: UInt8, _ style: Int) -> CGGlyph { ascii[style & 3][Int(c)] }

    func glyph(_ glyph: CGGlyph, _ style: Int) -> Entry {
        let style = style & 3
        return entry(.glyph(glyph, style: style)) { atlas in
            let font = atlas.metrics.faces[style]
            var g = glyph
            let ink = CTFontGetBoundingRectsForGlyphs(font, .horizontal, &g, nil, 1)
            return atlas.draw(ink, style, scale: CGPoint(x: atlas.metrics.stretch, y: 1), at: CGPoint(x: 0, y: atlas.metrics.baseline)) { c in
                var at = CGPoint.zero
                CTFontDrawGlyphs(font, &g, &at, 1, c)
            }
        }
    }

    /// One character over `cells` cells, which may come from another font.
    func cluster(_ text: String, _ style: Int, cells: Int, centered: Bool = false) -> Entry {
        let style = style & 3
        return entry(.cluster(text, style: style, cells: cells, centered: centered)) { atlas in
            let m = atlas.metrics
            let line = CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: [
                .font: m.faces[style], NSAttributedString.Key(kCTForegroundColorFromContextAttributeName as String): true,
            ]))
            let advance = CGFloat(CTLineGetTypographicBounds(line, nil, nil, nil)) * m.stretch
            let width = CGFloat(cells * m.cellWidth)
            let colored = (CTLineGetGlyphRuns(line) as! [CTRun]).contains { run in
                let font = (CTRunGetAttributes(run) as NSDictionary)[kCTFontAttributeName] as! CTFont
                return CTFontGetSymbolicTraits(font).contains(.traitColorGlyphs)
            }
            var ink = CTLineGetBoundsWithOptions(line, .useGlyphPathBounds)
            if colored || ink.isNull || ink.isEmpty { ink = CTLineGetBoundsWithOptions(line, []) }
            var (scale, x, y) = (CGPoint(x: m.stretch, y: 1), CGFloat(0), m.baseline)
            if advance > width + 0.5 {
                // It gets smaller around the middle of its line.
                let by = width / advance
                scale = CGPoint(x: m.stretch * by, y: by)
                y = CGFloat(m.cellHeight) / 2 + (m.baseline - CGFloat(m.cellHeight) / 2) * by
            } else if centered || cells > 1 {
                // A narrower wide character sits in the middle of its two cells.
                x = (width - advance) / 2
            }
            return atlas.draw(ink, style, scale: scale, at: CGPoint(x: x, y: y), colored: colored) { c in
                c.textPosition = .zero
                CTLineDraw(line, c)
            }
        }
    }

    /// The rectangles of a line, block or Powerline character, and what else of it is a drawing.
    func shape(_ character: UInt32) -> ([(CGRect, Float)], Entry?) {
        if let known = shapes[character] { return (known, entries[.shape(character)]) }
        let m = metrics
        let size = (Float(m.cellWidth), Float(m.cellHeight), Float(m.textSize))
        var d = [Float](repeating: 0, count: 256)
        let count = goatty_shape(character, size.0, size.1, size.2, &d, d.count)
        if count > d.count {
            d = [Float](repeating: 0, count: count)
            _ = goatty_shape(character, size.0, size.1, size.2, &d, d.count)
        }
        guard count > 0 else {
            shapes[character] = []
            return ([], nil)
        }
        var at = 0
        func next() -> CGFloat {
            defer { at += 1 }
            return at < count ? CGFloat(d[at]) : 0
        }
        let rects = (0..<Int(next())).map { _ in
            let (left, top, right, bottom, alpha) = (next(), next(), next(), next(), next())
            return (CGRect(x: left, y: top, width: right - left, height: bottom - top), Float(alpha))
        }
        let paths = (0..<Int(next())).map { _ in
            let stroke = next()
            let path = CGMutablePath()
            for _ in 0..<Int(next()) {
                switch Int(next()) {
                case 0: path.move(to: CGPoint(x: next(), y: next()))
                case 1: path.addLine(to: CGPoint(x: next(), y: next()))
                case 2:
                    let (a, b, c) = (CGPoint(x: next(), y: next()), CGPoint(x: next(), y: next()), CGPoint(x: next(), y: next()))
                    path.addCurve(to: c, control1: a, control2: b)
                default: path.closeSubpath()
                }
            }
            return (path as CGPath, stroke)
        }
        shapes[character] = rects
        if paths.isEmpty { return (rects, nil) }
        let cell = CGRect(x: 0, y: 0, width: m.cellWidth, height: m.cellHeight)
        return (rects, entry(.shape(character)) { atlas in
            atlas.paint(cell) { c in
                for (path, stroke) in paths {
                    c.addPath(path)
                    if stroke < 0 { c.fillPath() } else {
                        c.setLineWidth(stroke)
                        c.strokePath()
                    }
                }
            }
        })
    }

    /// One cell of a wavy line. Its top is the underline's.
    func wave() -> Entry {
        entry(.wave) { atlas in
            let m = atlas.metrics
            let high = min(max(CGFloat(m.cellHeight) - m.underline - m.stroke, m.stroke), m.stroke * 2)
            let half = CGFloat(m.cellWidth) / 2
            let box = CGRect(x: 0, y: -m.stroke.rounded(.up), width: CGFloat(m.cellWidth), height: (high + m.stroke * 3).rounded(.up))
            return atlas.paint(box) { c in
                c.setLineWidth(m.stroke)
                c.move(to: CGPoint(x: -half, y: high / 2))
                // From the cell before to the one after it, so that they meet.
                for i in -1..<3 {
                    let x = CGFloat(i) * half
                    c.addQuadCurve(to: CGPoint(x: x + half, y: high / 2), control: CGPoint(x: x + half / 2, y: i % 2 == 0 ? -high / 2 : high * 1.5))
                }
                c.strokePath()
            }
        }
    }

    /// What one takes hold of at an end of the selection: a drop with its corner at the point.
    func handle(start: Bool, radius: CGFloat) -> Entry {
        entry(.handle(start, Int(radius))) { atlas in
            atlas.paint(CGRect(x: start ? -radius * 2 : 0, y: 0, width: radius * 2, height: radius * 2)) { c in
                c.addEllipse(in: CGRect(x: start ? -radius * 2 : 0, y: 0, width: radius * 2, height: radius * 2))
                c.addRect(CGRect(x: start ? -radius : 0, y: 0, width: radius, height: radius))
                c.fillPath()
            }
        }
    }

    private func entry(_ key: Key, _ make: (Atlas) -> Entry?) -> Entry {
        if let e = entries[key] { return e }
        if let e = make(self) {
            entries[key] = e
            return e
        }
        // Full: from the start, with new pictures. The old ones may still be on their way to the screen.
        startOver()
        let e = make(self) ?? Entry()
        entries[key] = e
        return e
    }

    private func startOver() {
        generation += 1
        entries = [:]
        shapes = [:]
        shelves = [Shelves(Self.size), Shelves(Self.colorSize)]
        masks = Self.texture(gpu, .r8Unorm, Self.size) ?? masks
        colors = gpu.empty
    }

    /// Text whose ink is `ink` around its baseline, y pointing up.
    private func draw(_ ink: CGRect, _ style: Int, scale: CGPoint, at: CGPoint, colored: Bool = false, _ text: (CGContext) -> Void) -> Entry? {
        guard !ink.isNull, ink.width > 0, ink.height > 0 else { return Entry() }
        let face = metrics.fonts.face(style)
        let thick = face.thicken ? metrics.textSize / 28 : 0
        let box = CGRect(x: at.x + ink.minX * scale.x, y: at.y - ink.maxY * scale.y, width: ink.width * scale.x, height: ink.height * scale.y).insetBy(dx: -1 - thick, dy: -1 - thick)
        // No glyph reaches further than the lines around it.
        let most = CGRect(x: -metrics.cellWidth * 4, y: -metrics.cellHeight, width: metrics.cellWidth * 16, height: metrics.cellHeight * 3)
        return paint(box.intersection(most).integral, colored: colored) { c in
            c.translateBy(x: at.x, y: at.y)
            c.scaleBy(x: scale.x, y: -scale.y)
            if thick > 0 {
                c.setTextDrawingMode(.fillStroke)
                c.setLineWidth(thick)
            }
            text(c)
        }
    }

    /// Draws into a new place, in coordinates of the cell with y pointing down. Nil: there's no room left.
    private func paint(_ box: CGRect, colored: Bool = false, _ what: (CGContext) -> Void) -> Entry? {
        let (w, h) = (Int(box.width), Int(box.height))
        guard w > 0, h > 0, w < Self.colorSize, h < Self.colorSize else { return Entry() }
        // Most terminals never show a character with colors of its own.
        if colored, colors === gpu.empty { colors = Self.texture(gpu, .bgra8Unorm, Self.colorSize) ?? gpu.empty }
        guard let (x, y) = shelves[colored ? 1 : 0].place(w, h) else { return nil }
        let row = colored ? w * 4 : w
        var bytes = [UInt8](repeating: 0, count: row * h)
        bytes.withUnsafeMutableBytes { raw in
            let c = colored
                ? CGContext(data: raw.baseAddress, width: w, height: h, bitsPerComponent: 8, bytesPerRow: row, space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)
                : CGContext(data: raw.baseAddress, width: w, height: h, bitsPerComponent: 8, bytesPerRow: row, space: CGColorSpace(name: CGColorSpace.linearGray)!, bitmapInfo: CGImageAlphaInfo.none.rawValue)
            guard let c else { return }
            c.setAllowsFontSmoothing(false)
            c.setAllowsFontSubpixelQuantization(false)
            c.setFillColor(gray: 1, alpha: 1)
            c.setStrokeColor(gray: 1, alpha: 1)
            c.textMatrix = .identity
            // Rows go from top to bottom in the texture.
            c.translateBy(x: 0, y: CGFloat(h))
            c.scaleBy(x: 1, y: -1)
            c.translateBy(x: -box.minX, y: -box.minY)
            what(c)
        }
        (colored ? colors : masks).replace(region: MTLRegionMake2D(x, y, w, h), mipmapLevel: 0, withBytes: bytes, bytesPerRow: row)
        return Entry(x: UInt16(x), y: UInt16(y), width: UInt16(w), height: UInt16(h), left: Float(box.minX), top: Float(box.minY), colored: colored)
    }
}
