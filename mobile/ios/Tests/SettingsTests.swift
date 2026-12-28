@testable import Goatty
import GoattyCore
import XCTest

/// The list all settings pages are drawn from.
@MainActor
final class SettingsTests: XCTestCase {
    private var app: AppState { Running.app!.state }
    private let all = SettingsPage.allCases.flatMap { $0.sections.flatMap(\.settings) }

    private func fields(_ of: Settings) -> [String: String] {
        Dictionary(Mirror(reflecting: of).children.map { ($0.label!, "\($0.value)") }, uniquingKeysWith: { a, _ in a })
    }

    /// What a setting changes when it's set to something else.
    private func reached(_ x: Setting<Settings>, _ start: Settings) -> Set<String> {
        var s = start
        if let x = x as? ToggleSetting<Settings> { x.set(&s, !x.get(s)) }
        if let x = x as? AmountSetting<Settings> { x.set(&s, x.get(s) == x.range.lowerBound ? x.range.upperBound : x.range.lowerBound) }
        if let x = x as? WordsSetting<Settings> { x.set(&s, "a") }
        if let x = x as? TextsSetting<Settings> { x.set(&s, ["a"]) }
        let (was, now) = (fields(start), fields(s))
        return Set(now.keys.filter { was[$0] != now[$0] })
    }

    func testEverySettingChangesOnlyItself() {
        var seen = Set<String>()
        for x in all where x is ToggleSetting<Settings> || x is AmountSetting<Settings> || x is WordsSetting<Settings> || x is TextsSetting<Settings> {
            let r = reached(x, app.core.settings)
            XCTAssertEqual(r.count, 1, x.title)
            XCTAssertTrue(seen.isDisjoint(with: r), "\(x.title) twice")
            seen.formUnion(r)
        }
        XCTAssertGreaterThan(seen.count, 15)
    }

    func testEveryPageIsReachableOnce() {
        let to = SHELVES.flatMap { $0.places.map(\.to) }
        XCTAssertEqual(Set(to).count, to.count)
        for p in SettingsPage.allCases { XCTAssertTrue(to.contains(.settingsOf(p)) || (p == .keyBar && to.contains(.keyBar)), "\(p)") }
        for p in ShellPage.allCases { XCTAssertTrue(to.contains(.shellOf(p)), "\(p)") }
        for s in [Screen.prompt, .plugins, .snippets, .aliases, .expansions, .commands, .keys, .backup, .about] { XCTAssertTrue(to.contains(s), "\(s)") }
    }

    func testTextsAreShort() {
        for x in all {
            XCTAssertLessThanOrEqual(x.title.count, 34, x.title)
            if let d = (x as? ToggleSetting<Settings>)?.detail { XCTAssertLessThanOrEqual(d.count, 40, d) }
        }
        for p in SHELVES.flatMap(\.places) { XCTAssertLessThanOrEqual(p.summary.count, 40, p.summary) }
    }
}
