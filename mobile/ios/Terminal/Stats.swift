import QuartzCore

/// How long things take, for the overlay and for measuring on a phone.
final class Stats {
    private struct Window {
        private var values: [Double] = []
        private var n = 0

        mutating func add(_ v: Double) {
            if values.count < 240 { values.append(v) } else { values[n % 240] = v }
            n += 1
        }

        /// The middle one and one of the slowest, in milliseconds.
        var words: String {
            let sorted = values.sorted()
            let at = { (p: Int) in sorted.isEmpty ? 0 : sorted[(sorted.count - 1) * p / 100] * 1000 }
            return String(format: "%.2f/%.2f ms", at(50), at(95))
        }
    }

    private var pulls = Window()
    private var draws = Window()
    private var echoes = Window()
    /// Between frames that follow each other.
    private var gaps = Window()
    private var typedAt: Double?
    private var rows = 0
    private var frames = 0
    private var lastDraw = 0.0
    private var lastTold = 0.0

    func pulled(_ seconds: Double, _ fresh: Int) {
        pulls.add(seconds)
        rows = fresh
        if let typedAt, fresh > 0 {
            echoes.add(CACurrentMediaTime() - typedAt)
            self.typedAt = nil
        }
    }

    func drawn(_ seconds: Double) {
        draws.add(seconds)
        frames += 1
        let now = CACurrentMediaTime()
        if now - lastDraw < 0.1 { gaps.add(now - lastDraw) }
        lastDraw = now
    }

    func typed() { if typedAt == nil { typedAt = CACurrentMediaTime() } }

    /// Nil: it was told just now.
    func summary() -> String? {
        let now = CACurrentMediaTime()
        guard now - lastTold > 0.25 else { return nil }
        lastTold = now
        return "frames \(frames)\npull \(pulls.words)\ndraw \(draws.words)\ngap \(gaps.words)\nkey to frame \(echoes.words)\nrows \(rows)"
    }
}
