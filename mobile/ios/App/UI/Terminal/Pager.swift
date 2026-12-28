import SwiftUI

/// What fills the stage: a tab, and which of its panes where only one of them has room.
struct StagePage: Hashable {
    let tab: UInt64
    var pane: UInt64?
}

/// Tabs lie next to each other: a finger pulls the next one in, and any other
/// way to another tab goes the same way. The core hears of it as soon as the
/// finger is up. Until it answers, and until everything rests, a still picture
/// stands for whichever of the two pages isn't the live one.
@MainActor @Observable
final class Pager {
    /// The page that's there when all is at rest, and how far it's from its place.
    private(set) var front: StagePage?
    private(set) var at: CGFloat = 0

    /// The other one in sight, to the right of `front` (1) or to the left (-1).
    private(set) var beside: StagePage?
    private(set) var side: CGFloat = 1

    /// The one the core shows.
    private var live: StagePage?

    /// From one page to the next, with the gap between them.
    @ObservationIgnored var span: CGFloat = 1

    /// The furthest a page moves when there's none next to it.
    @ObservationIgnored var give: CGFloat = 72

    /// A finger faster than this turns the page, however short its way.
    @ObservationIgnored var fast: CGFloat = 420

    @ObservationIgnored private var held = false
    @ObservationIgnored private var from: CGFloat = 0
    @ObservationIgnored private let motion = Motion()

    /// How far a page is from its place, in points.
    func offsetOf(_ page: StagePage) -> CGFloat { page == beside && page != front ? at + side * span : at }

    /// 0: only `front` is in sight, 1: only `beside`.
    var part: CGFloat { beside == nil ? 0 : min(max(abs(at) / span, 0), 1) }

    /// Pages in sight that aren't live.
    var still: [StagePage] { [front, beside].compactMap { $0 }.filter { $0 != live } }

    // ---- a finger ----

    /// Pulled `dx` points from where it was. `next`: the page that way (1 or -1).
    func drag(_ dx: CGFloat, _ next: (StagePage, Int) -> StagePage?) {
        guard let page = front else { return }
        if !held {
            held = true
            motion.stop()
            from = at
        }
        let to = from + dx
        let way = to < 0 ? 1 : -1
        if to != 0, beside == nil || side != CGFloat(way) {
            beside = next(page, way)
            side = CGFloat(way)
        }
        at = beside != nil ? min(max(to, -span), span) : soft(to)
    }

    /// Let go with `velocity`; nil: it's not a swipe after all. Returns the page to go to.
    func release(_ velocity: CGFloat?) -> StagePage? {
        guard held else { return nil }
        held = false
        let other = beside
        let over = other != nil && velocity.map { turns(at, $0) } == true
        if over {
            beside = front
            front = other
            at += side * span
            side = -side
        }
        let (start, v) = (at, velocity ?? 0)
        let w: CGFloat = 20.5
        move(for: 0.6) { t in (start + (v + w * start) * t) * exp(-w * t) }
        return over ? other : nil
    }

    /// Far enough, or fast enough, and not on the way back.
    private func turns(_ at: CGFloat, _ velocity: CGFloat) -> Bool {
        let there = velocity * (at < 0 ? -1 : 1)
        return there > fast || abs(at) > span * 0.4 && there > -fast
    }

    /// Less and less, for a page with none next to it.
    private func soft(_ to: CGFloat) -> CGFloat { (to < 0 ? -1 : 1) * give * (1 - 1 / (abs(to) * 0.5 / give + 1)) }

    // ---- every other way ----

    /// The core shows `page` now. `order` is each page's place in the row, nil
    /// for one that's gone.
    func show(_ page: StagePage, _ order: (StagePage) -> Int?) {
        if page == live { return }
        live = page
        // The one the finger went to.
        if page == front { return }
        let old = front
        let (a, b) = (old.flatMap(order), order(page))
        front = page
        motion.stop()
        held = false
        // The same tab with or without its other panes isn't another page.
        let same = old.map { $0.tab == page.tab && ($0.pane == nil || page.pane == nil) } == true
        guard let a, let b, a != b, !same, !UIAccessibility.isReduceMotionEnabled else { return rest() }
        beside = old
        side = b > a ? -1 : 1
        let start = -side * span
        at = start
        move(for: 0.26) { t in start * pow(1 - t / 0.26, 3) }
    }

    private func rest() {
        at = 0
        beside = nil
    }

    private func move(for seconds: CGFloat, _ way: @escaping (CGFloat) -> CGFloat) {
        let start = at
        motion.run { [weak self] t in
            guard let self else { return false }
            if start != 0, t < seconds {
                // Never past its place: there may be nothing on that side.
                let now = way(t)
                at = (now < 0) == (start < 0) ? now : 0
                return true
            }
            at = 0
            // The live terminal takes its place before the picture goes.
            if live != front, t < seconds + 2 { return true }
            if live != front { front = live }
            beside = nil
            return false
        }
    }
}

/// Calls something before every frame, with the seconds since it began, for as long as it wants to.
@MainActor
final class Motion {
    private var link: CADisplayLink?

    func run(_ step: @escaping @MainActor (CGFloat) -> Bool) {
        stop()
        let target = Ticker(step, over: { [weak self] in self?.stop() })
        let new = CADisplayLink(target: target, selector: #selector(Ticker.tick))
        new.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 120, preferred: 120)
        new.add(to: .main, forMode: .common)
        link = new
    }

    func stop() {
        link?.invalidate()
        link = nil
    }

    private final class Ticker: NSObject {
        private let step: @MainActor (CGFloat) -> Bool
        private let over: @MainActor () -> Void
        private let began = CACurrentMediaTime()
        init(_ step: @escaping @MainActor (CGFloat) -> Bool, over: @escaping @MainActor () -> Void) {
            self.step = step
            self.over = over
        }
        @MainActor @objc func tick(_ link: CADisplayLink) { if !step(CGFloat(link.targetTimestamp - began)) { over() } }
    }
}
