import CoreText
import Metal
import UIKit

/// Draws display lists. What a row looks like is worked out once and found
/// again by its hash, so scrolling and typing only cost the new rows.
final class Painter {
    private final class Row {
        /// The row's words, with text positions into `text`.
        var words: [Int32] = []
        var text: [UInt16] = []
        var back: [Quad] = []
        var front: [Quad] = []
        /// The atlas' generation the quads belong to; -1: there are none yet.
        var made = -1
        var frame = 0
    }

    /// A part of the frame that's drawn in one go.
    private struct Step {
        var first: Int
        var count = 0
        var picture: MTLTexture?
        var space: Space
    }

    /// As the shader reads it: where the quads' origin is, and how large a pixel of theirs.
    private struct Space {
        var width: Float = 0
        var height: Float = 0
        var x: Float = 0
        var y: Float = 0
        var scale: Float = 1
        var pad: Float = 0
    }

    var atlas: Atlas? {
        didSet { if atlas !== oldValue { rows.values.forEach { $0.made = -1 } } }
    }
    private let loadImage: (UInt64, UnsafeMutableRawBufferPointer) -> Bool

    private var rows: [UInt64: Row] = [:]
    private var order: [Row?] = []
    private var frame = 0

    /// Rows that were new in the last frame.
    private(set) var fresh = 0

    init(_ loadImage: @escaping (UInt64, UnsafeMutableRawBufferPointer) -> Bool) { self.loadImage = loadImage }

    /// The next `take` comes from another pane: keep nothing.
    func forget() {
        rows = [:]
        order = []
        images = [:]
    }

    /// Take over the rows of a new frame.
    func take(_ list: DisplayList) {
        frame += 1
        fresh = 0
        order.removeAll(keepingCapacity: true)
        for i in 0..<list.tableRows {
            let hash = list.rowHash(i)
            let at = list.rowContents(i)
            if at != 0 {
                let row = Row()
                copy(list, at, row)
                rows[hash] = row
                fresh += 1
            }
            let row = rows[hash]
            row?.frame = frame
            order.append(row)
        }
        rows = rows.filter { $0.value.frame == frame }
    }

    private func copy(_ list: DisplayList, _ at: Int, _ row: Row) {
        let w = list.words + at
        let (backs, runs, shapes) = (Int(w[0]), Int(w[1]), Int(w[2]))
        row.words = Array(UnsafeBufferPointer(start: w, count: 3 + backs * 3 + runs * 6 + shapes * 3))
        var from = Int.max
        var to = 0
        for r in 0..<runs {
            let p = 3 + backs * 3 + r * 6
            from = min(from, Int(w[p + 4]))
            to = max(to, Int(w[p + 4] + w[p + 5]))
        }
        guard to > from else { return }
        row.text = Array(UnsafeBufferPointer(start: list.text + from, count: to - from))
        for r in 0..<runs { row.words[3 + backs * 3 + r * 6 + 4] -= Int32(from) }
    }

    // ---- a frame ----

    private var quads: [Quad] = []
    private var steps: [Step] = []
    private var space = Space()

    /// Starts a frame of this size.
    func begin(_ size: CGSize) {
        quads.removeAll(keepingCapacity: true)
        steps.removeAll(keepingCapacity: true)
        space = Space(width: Float(size.width), height: Float(size.height))
    }

    /// What comes next is drawn from here, this large.
    func from(_ x: CGFloat, _ y: CGFloat, _ scale: CGFloat = 1) { (space.x, space.y, space.scale) = (Float(x), Float(y), Float(scale)) }

    private func step() {
        if let s = steps.last, s.picture == nil, s.space.x == space.x, s.space.y == space.y, s.space.scale == space.scale { return }
        steps.append(Step(first: quads.count, space: space))
    }

    private func add(_ q: Quad) {
        step()
        quads.append(q)
        steps[steps.count - 1].count += 1
    }

    func rect(_ x: CGFloat, _ y: CGFloat, _ width: CGFloat, _ height: CGFloat, _ color: UInt32) {
        add(Quad(x: Float(x), y: Float(y), width: Float(width), height: Float(height), color: color))
    }

    func entry(_ e: Atlas.Entry, _ x: CGFloat, _ y: CGFloat, _ color: UInt32) {
        if e.width > 0 { add(e.quad(Float(x), Float(y), color)) }
    }

    /// The first row of the viewport is at the origin, with the rows above it over that.
    func draw(_ list: DisplayList) {
        guard let atlas else { return }
        var generation = -1
        // The atlas starts over when it's full: then nothing made before it counts.
        for _ in 0..<2 where generation != atlas.generation {
            generation = atlas.generation
            for case let row? in order where row.made != atlas.generation { make(row, atlas) }
        }
        let m = atlas.metrics
        draw(list, m, DisplayList.Picture.belowBackground)
        eachRow(list, m, \.back)
        draw(list, m, DisplayList.Picture.belowText)
        eachRow(list, m, \.front)
        draw(list, m, DisplayList.Picture.aboveText)
    }

    private func eachRow(_ list: DisplayList, _ m: Metrics, _ part: KeyPath<Row, [Quad]>) {
        for (i, row) in order.enumerated() {
            guard let row else { continue }
            let all = row[keyPath: part]
            if all.isEmpty { continue }
            step()
            let y = Float((i - list.above) * m.cellHeight)
            let first = quads.count
            quads.append(contentsOf: all)
            quads.withUnsafeMutableBufferPointer { q in for n in first..<q.count { q[n].y += y } }
            steps[steps.count - 1].count += all.count
        }
    }

    private func make(_ row: Row, _ atlas: Atlas) {
        row.made = atlas.generation
        row.back.removeAll(keepingCapacity: true)
        row.front.removeAll(keepingCapacity: true)
        let m = atlas.metrics
        let (cell, high) = (Float(m.cellWidth), Float(m.cellHeight))
        row.words.withUnsafeBufferPointer { w in
            var p = 3
            for _ in 0..<Int(w[0]) {
                row.back.append(Quad(x: Float(w[p]) * cell, y: 0, width: Float(w[p + 1] - w[p]) * cell, height: high, color: UInt32(bitPattern: w[p + 2])))
                p += 3
            }
            for _ in 0..<Int(w[1]) {
                row.text.withUnsafeBufferPointer { t in
                    let text = UnsafeBufferPointer(rebasing: t[Int(w[p + 4])..<Int(w[p + 4] + w[p + 5])])
                    Self.run(atlas, Int(w[p]) * m.cellWidth, cells: Int(w[p + 1]), UInt32(bitPattern: w[p + 2]), Int(w[p + 3]), text) { row.front.append($0) }
                }
                p += 6
            }
            for _ in 0..<Int(w[2]) {
                let color = UInt32(bitPattern: w[p + 2])
                let (rects, drawing) = atlas.shape(UInt32(bitPattern: w[p + 1]))
                let x = Float(w[p]) * cell
                for (r, alpha) in rects {
                    row.front.append(Quad(x: x + Float(r.minX), y: Float(r.minY), width: Float(r.width), height: Float(r.height), color: fade(color, CGFloat(alpha))))
                }
                if let drawing, drawing.width > 0 { row.front.append(drawing.quad(x, 0, color)) }
                p += 3
            }
        }
    }

    /// Text of `cells` cells in one look, its first cell at `x`.
    private static func run(_ atlas: Atlas, _ x: Int, cells: Int, _ color: UInt32, _ style: Int, _ text: UnsafeBufferPointer<UInt16>, _ add: (Quad) -> Void) {
        let m = atlas.metrics
        func put(_ e: Atlas.Entry, _ x: Float) { if e.width > 0 { add(e.quad(x, 0, color)) } }
        if style & DisplayList.ascii == 0 {
            if !text.isEmpty { put(atlas.cluster(String(decoding: text, as: UTF16.self), style, cells: cells), Float(x)) }
        } else if !m.isEven(style) {
            // A font that isn't made for terminals: each letter goes into the middle of its own cell.
            for (i, c) in text.enumerated() where c != 0x20 {
                put(atlas.cluster(String(UnicodeScalar(UInt8(truncatingIfNeeded: c))), style, cells: 1, centered: true), Float(x + i * m.cellWidth))
            }
        } else if m.ligatures, text.count > 1 {
            let line = CTLineCreateWithAttributedString(NSAttributedString(string: String(decoding: text, as: UTF16.self), attributes: [.font: m.font(style)]))
            for run in CTLineGetGlyphRuns(line) as! [CTRun] {
                let n = CTRunGetGlyphCount(run)
                var glyphs = [CGGlyph](repeating: 0, count: n)
                var places = [CGPoint](repeating: .zero, count: n)
                CTRunGetGlyphs(run, CFRange(), &glyphs)
                CTRunGetPositions(run, CFRange(), &places)
                for i in 0..<n { put(atlas.glyph(glyphs[i], style), Float(x) + Float((places[i].x * m.stretch).rounded())) }
            }
        } else {
            for (i, c) in text.enumerated() where c != 0x20 {
                let glyph = atlas.letter(UInt8(truncatingIfNeeded: c & 0x7f), style)
                let e = glyph != 0 ? atlas.glyph(glyph, style) : atlas.cluster(String(UnicodeScalar(UInt8(truncatingIfNeeded: c))), style, cells: 1)
                put(e, Float(x + i * m.cellWidth))
            }
        }
        guard style & (DisplayList.underline | DisplayList.undercurl | DisplayList.strike) != 0 else { return }
        let width = Float(cells * m.cellWidth)
        if style & DisplayList.underline != 0 { add(Quad(x: Float(x), y: Float(m.underline), width: width, height: Float(m.stroke), color: color)) }
        if style & DisplayList.strike != 0 { add(Quad(x: Float(x), y: Float((m.baseline * 0.7).rounded(.down)), width: width, height: Float(m.stroke), color: color)) }
        if style & DisplayList.undercurl != 0 {
            let e = atlas.wave()
            for i in 0..<cells { add(e.quad(Float(x + i * m.cellWidth), Float(m.underline), color)) }
        }
    }

    func run(_ x: Int, _ y: Int, cells: Int, _ color: UInt32, _ style: Int, _ text: UnsafeBufferPointer<UInt16>) {
        guard let atlas else { return }
        Self.run(atlas, x, cells: cells, color, style, text) { q in
            var q = q
            q.y += Float(y)
            add(q)
        }
    }

    // ---- images ----

    private struct Kept {
        let texture: MTLTexture
        var used: Int
        var bytes: Int { texture.width * texture.height * 4 }
    }

    private var images: [UInt64: Kept] = [:]
    private static let imageBytes = 96 << 20

    private func draw(_ list: DisplayList, _ m: Metrics, _ layer: Int) {
        for i in 0..<list.imageCount {
            let p = list.image(i)
            guard p.layer == layer, let texture = texture(p) else { continue }
            let part = { (v: CGFloat) in UInt16(min(max(v, 0), 1) * 65535) }
            let q = Quad(
                x: Float(p.x) * Float(m.cellWidth), y: Float(p.y) * Float(m.cellHeight), width: Float(p.cols) * Float(m.cellWidth), height: Float(p.rows) * Float(m.cellHeight),
                fromX: part(p.left), fromY: part(p.top), fromWidth: part(p.right - p.left), fromHeight: part(p.bottom - p.top), color: 0xffffffff)
            steps.append(Step(first: quads.count, count: 1, picture: texture, space: space))
            quads.append(q)
        }
    }

    private func texture(_ p: DisplayList.Picture) -> MTLTexture? {
        if images[p.id] != nil {
            images[p.id]!.used = frame
            return images[p.id]!.texture
        }
        let bytes = p.width * p.height * 4
        guard p.width > 0, p.height > 0, max(p.width, p.height) <= 16384, bytes <= Self.imageBytes, let gpu = Gpu.shared else { return nil }
        let pixels = UnsafeMutableRawBufferPointer.allocate(byteCount: bytes, alignment: 16)
        defer { pixels.deallocate() }
        guard loadImage(p.id, pixels) else { return nil }
        let d = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .rgba8Unorm, width: p.width, height: p.height, mipmapped: false)
        d.storageMode = .shared
        guard let new = gpu.device.makeTexture(descriptor: d) else { return nil }
        new.replace(region: MTLRegionMake2D(0, 0, p.width, p.height), mipmapLevel: 0, withBytes: pixels.baseAddress!, bytesPerRow: p.width * 4)
        images[p.id] = Kept(texture: new, used: frame)
        var all = images.values.reduce(0) { $0 + $1.bytes }
        for (id, old) in images.sorted(by: { $0.value.used < $1.value.used }) where all > Self.imageBytes && id != p.id {
            all -= old.bytes
            images[id] = nil
        }
        return new
    }

    func trim() { images = [:] }

    // ---- to the GPU ----

    private var buffers: [MTLBuffer?] = [nil, nil, nil]
    private var turn = 0
    /// The GPU is at most this many frames behind.
    private let free = DispatchSemaphore(value: 3)

    /// Encodes what was drawn since `begin`. The buffer isn't committed yet.
    func encode(to target: MTLTexture, background: UInt32) -> MTLCommandBuffer? {
        guard let gpu = Gpu.shared, let commands = gpu.queue.makeCommandBuffer() else { return nil }
        let pass = MTLRenderPassDescriptor()
        let c = { (shift: UInt32) in Double(background >> shift & 0xff) / 255 }
        pass.colorAttachments[0].texture = target
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].storeAction = .store
        pass.colorAttachments[0].clearColor = MTLClearColor(red: c(16), green: c(8), blue: c(0), alpha: 1)
        free.wait()
        commands.addCompletedHandler { [free] _ in free.signal() }
        guard let encoder = commands.makeRenderCommandEncoder(descriptor: pass) else { return commands }
        defer { encoder.endEncoding() }
        let size = quads.count * MemoryLayout<Quad>.stride
        guard size > 0 else { return commands }
        turn = (turn + 1) % buffers.count
        if (buffers[turn]?.length ?? 0) < size { buffers[turn] = gpu.device.makeBuffer(length: size + size / 2, options: .storageModeShared) }
        guard let buffer = buffers[turn] else { return commands }
        quads.withUnsafeBytes { buffer.contents().copyMemory(from: $0.baseAddress!, byteCount: size) }
        encoder.setVertexBuffer(buffer, offset: 0, index: 0)
        for s in steps where s.count > 0 {
            var space = s.space
            encoder.setVertexBytes(&space, length: MemoryLayout<Space>.stride, index: 1)
            encoder.setRenderPipelineState(s.picture == nil ? gpu.quads : gpu.pictures)
            encoder.setFragmentTexture(s.picture ?? atlas?.masks ?? gpu.empty, index: 0)
            if s.picture == nil { encoder.setFragmentTexture(atlas?.colors ?? gpu.empty, index: 1) }
            encoder.drawPrimitives(type: .triangleStrip, vertexStart: 0, vertexCount: 4, instanceCount: s.count, baseInstance: s.first)
        }
        return commands
    }
}

/// `color` with less of its own opacity.
func fade(_ color: UInt32, _ alpha: CGFloat) -> UInt32 { alpha >= 1 ? color : color & 0xffffff | UInt32(CGFloat(color >> 24) * alpha) << 24 }
