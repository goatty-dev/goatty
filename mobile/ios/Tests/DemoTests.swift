@testable import Goatty
import GoattyCore
import UIKit
import XCTest

/// The whole app with the host that lives inside it. With `SHOTS` set to a
/// folder, whoever runs this puts a picture of every step there: see
/// scripts/ios-shots.sh.
@MainActor
final class DemoTests: XCTestCase {
    private var state: AppState!
    private var core: Core { state.core }

    private func front() -> TabView_? { core.workspace.flatMap { w in w.tabs.first { $0.id == w.active } } }
    private func pane() -> Pane? { front()?.front?.pane.flatMap { core.app.pane(id: $0) } }

    private func until(_ what: String, _ seconds: Double = 20, _ done: () -> Bool) async throws {
        let end = Date.now + seconds
        while !done() {
            if Date.now > end {
                let text = pane()?.screenText().filter { !$0.isEmpty } ?? []
                XCTFail("\(what): said \(state.message ?? "nothing"), at \(state.stack), text \(text)")
                throw CancellationError()
            }
            try await Task.sleep(for: .milliseconds(50))
        }
    }

    private func shoot(_ what: String, _ rest: Double = 0.9) async throws {
        try await Task.sleep(for: .seconds(rest))
        guard let dir = ProcessInfo.processInfo.environment["SHOTS"] else { return }
        let want = URL(filePath: dir).appending(path: "\(what).want")
        try Data().write(to: want)
        let end = Date.now + 20
        while FileManager.default.fileExists(atPath: want.path), Date.now < end { try await Task.sleep(for: .milliseconds(50)) }
    }

    private func turn(_ to: UIInterfaceOrientationMask) async throws {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        scene?.requestGeometryUpdate(.iOS(interfaceOrientations: to))
        try await Task.sleep(for: .seconds(1.2))
    }

    override func setUp() async throws {
        state = try XCTUnwrap(Running.app).state
        try? core.app.forgetHost(id: "demo")
        state.goTo(.home)
    }

    override func tearDown() async throws {
        try? core.app.forgetHost(id: "demo")
        try await turn(.portrait)
    }

    func testEveryScreen() async throws {
        try await shoot("01-welcome", 2)
        state.lookAround()
        try await until("the workspace") { front()?.panes.count == 2 && pane()?.screenText().contains { $0.contains("This is a demo") } == true }
        XCTAssertEqual(state.top, .terminal)
        try await shoot("02-terminal")

        let term = try XCTUnwrap(state.terminal)
        term.view?.showKeyboard()
        try await shoot("03-keyboard", 1.5)
        term.view?.insertText("ls")
        try await until("what was typed") { pane()?.screenText().contains { $0.hasSuffix("ls") } == true }
        term.view?.insertText("\n")
        try await until("its answer") { pane()?.screenText().contains { $0.contains("Cargo.toml") } == true }
        term.view?.selectAll(nil)
        try await shoot("03-selected")
        term.view?.insertText(" ")
        term.view?.hideKeyboard()
        term.sheet = .menu
        try await shoot("04-menu")
        term.sheet = nil
        term.composer = true
        try await shoot("05-composer")
        term.composer = false
        try await turn(.landscapeRight)
        try await shoot("06-landscape")
        try await turn(.portrait)

        // The keyboard goes with the terminal it was for.
        term.view?.showKeyboard()
        try await until("the focus") { term.view?.isFirstResponder == true }
        let typedInto = term.view
        state.toWorkspace()
        // At once, not when the terminal is gone at last.
        XCTAssertNotEqual(typedInto?.isFirstResponder, true, "no keyboard over the tabs")
        try await shoot("07-tabs")
        state.go(.terminal)
        state.act(.split(side: .down))
        try await until("another pane") { front()?.panes.count == 3 && front()!.panes.allSatisfy { $0.pane != nil } }
        state.act(.newFloating)
        try await until("a floating one") { front()?.panes.contains(where: \.floating) == true && front()!.panes.allSatisfy { $0.pane != nil } }
        try await shoot("08-panes")
        state.act(.closePane)
        try await until("it's gone") { front()?.panes.count == 3 }

        // An agent asks for something in the other tab, and the start screen says so.
        try await until("the agent") { !core.app.startView().agents.isEmpty }
        state.goTo(.home)
        try await shoot("09-home")
        state.finder = .everything
        try await shoot("10-finder")
        state.finder = nil
        state.asking = .close(uid: core.workspace!.uid, name: "Weather")
        try await shoot("11-dialog")
        state.asking = nil

        state.goTo(.hosts)
        try await shoot("12-hosts")
        state.go(.host("demo"))
        try await shoot("13-host")
        state.go(.editHost(nil))
        try await shoot("14-form")
        state.goTo(.hosts)
        state.go(.addHost)
        try await shoot("15-add-host")
        state.goTo(.settings)
        try await shoot("16-settings")
        for (i, page) in SettingsPage.allCases.enumerated() {
            state.go(.settingsOf(page))
            try await shoot("\(17 + i)-\(page)")
            state.back()
        }
        for (name, screen) in [("themes", Screen.themes), ("fonts", .fonts), ("key-bar", .keyBar), ("plugins", .plugins), ("snippets", .snippets), ("prompt", .prompt), ("keys", .keys), ("backup", .backup), ("about", .about)] {
            state.goTo(.settings)
            state.go(screen)
            try await shoot("30-\(name)")
        }
        state.goTo(.home)
        state.go(.notices)
        try await shoot("40-notices")

        // Locked, nothing of it is there.
        state.lock.asking = true
        state.lock.left()
        state.lock.returned(.onOpen)
        XCTAssertTrue(state.lock.locked)
        try await shoot("41-locked")
        state.lock.open()
        state.lock.asking = false

        state.goTo(.home)
        state.look(core.workspace!.uid)
        try await until("all its tabs") { state.top == .workspace }
        try await shoot("42-workspace")
        state.run { [core] in try core.app.forgetHost(id: "demo") }
        try await until("no workspace") { core.workspace == nil && state.top == .home }
        XCTAssertNil(core.app.opening())
    }
}
