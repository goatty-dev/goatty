import CoreGraphics
import Foundation

/// How far the text is moved, in pixels: between two lines, and past the first
/// or the last one. Lines the host still has count only once they're here:
/// there's nothing to show for them, so for a finger they are an end like any
/// other.
final class Travel {
    /// The text is this much further down than its lines say. 0 up to a line.
    private(set) var fraction: CGFloat = 0

    /// What a finger pulled past an end, all of it. Below 0 at the newest line.
    private var pulled: CGFloat = 0

    /// The most the text gives way.
    var give: CGFloat = 1
    private var from: TimeInterval = 0
    private var start: CGFloat = 0
    private var speed: CGFloat = 0
    private var back = false

    /// Where the text gave way to, at an end.
    private(set) var pull: CGFloat = 0

    /// A finger moves the text by half of its way at first.
    private static let soft: CGFloat = 0.5
    private static let stiff: CGFloat = 22

    func reset() {
        fraction = 0
        letGo()
    }

    /// Whole lines again, without moving the pull.
    func align() { fraction = 0 }

    private func letGo() {
        pulled = 0
        pull = 0
        speed = 0
        back = false
    }

    /// Move the text down by `dy`, for older lines. There are `above` lines
    /// over the view and `below` under it, each `line` pixels high. Returns the
    /// lines to scroll, and the pixels an end was in the way of.
    func by(_ dy: CGFloat, line: CGFloat, above: Int, below: Int) -> (lines: Int, rest: CGFloat) {
        let want = fraction + dy
        let at = min(max(want, -CGFloat(max(0, below)) * line), CGFloat(max(0, above)) * line)
        // A hair below the next line is the next line.
        let lines = Int((at / line + 0.001).rounded(.down))
        fraction = min(max(at - CGFloat(lines) * line, 0), line)
        return (lines, want - at)
    }

    // ---- past the end ----

    /// A finger moves by `dy` while the text is past an end. Returns what's left when it's back.
    func loosen(_ dy: CGFloat) -> CGFloat {
        hold()
        if pulled == 0 { return dy }
        let now = pulled + dy
        if now != 0, (now > 0) == (pulled > 0) {
            pulled = now
            pull = shown(now)
            return 0
        }
        letGo()
        return now
    }

    /// The finger goes on where the text can't.
    func pullOn(_ by: CGFloat) {
        hold()
        pulled += by
        pull = shown(pulled)
    }

    /// Less and less, up to `give`.
    private func shown(_ raw: CGFloat) -> CGFloat { (raw < 0 ? -1 : 1) * give * (1 - 1 / (abs(raw) * Self.soft / give + 1)) }

    /// A finger catches the text on its way back.
    private func hold() {
        guard back else { return }
        let part = min(abs(pull) / give, 0.99)
        pulled = (pull < 0 ? -1 : 1) * give / Self.soft * part / (1 - part)
        back = false
    }

    /// Back to the end, as a spring that doesn't swing. `v`: pixels per second it still has.
    func release(_ now: TimeInterval, _ v: CGFloat = 0) {
        if pull == 0, v == 0 { return letGo() }
        pulled = 0
        back = true
        from = now
        start = pull
        speed = v
    }

    /// Where the spring is at `now`. False once it's there.
    @discardableResult
    func spring(_ now: TimeInterval) -> Bool {
        guard back else { return false }
        let t = CGFloat(min(now - from, 10))
        pull = (start + (speed + Self.stiff * start) * t) * exp(-Self.stiff * t)
        if t > 0.05, abs(pull) < 0.5 { letGo() }
        return back
    }

    /// What a fling still has when it gets to an end: enough to notice, never a jump.
    func bump(_ v: CGFloat) -> CGFloat {
        let most = give * Self.stiff * 0.8
        return min(max(v * 0.12, -most), most)
    }

    /// Older lines arrived: what was pulled out is a way between them now.
    func adopt(line: CGFloat, above: Int) -> Int {
        if back || pull <= 0 || above <= 0 { return 0 }
        let dy = pull
        letGo()
        return by(dy, line: line, above: above, below: 0).lines
    }
}
