import XCTest

/// Taps the demo's notice away. It also goes by itself after a while, maybe right now: a tap on the button would fail then.
@MainActor private func dismissNotice(_ app: XCUIApplication) {
    let button = app.buttons["Dismiss"].firstMatch
    guard button.waitForExistence(timeout: 8) else { return }
    sleep(1) // It slides in.
    guard let at = try? button.snapshot().frame else { return }
    app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: at.midX, dy: at.midY)).tap()
    XCTAssertTrue(button.waitForNonExistence(timeout: 25), "the notice goes")
}

/// Real fingers on the real app, with the host that lives inside it.
@MainActor
final class TouchTests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() async throws {
        continueAfterFailure = false
        app = XCUIApplication()
        app.launch()
        let demo = app.buttons["Look around first"]
        // The app goes back to where one was.
        for _ in 0..<20 where !line("$").exists {
            if demo.exists { demo.tap() } else if starting("Weather").exists { openWeather() }
            sleep(1)
        }
        XCTAssertTrue(line("This is a demo").waitForExistence(timeout: 20), app.debugDescription)
        // The demo's agent asks for something, over the first lines.
        dismissNotice(app)
    }

    override func tearDown() async throws {
        if testRun?.hasSucceeded == false { shoot("failed-\(name.filter(\.isLetter))") }
        XCUIDevice.shared.orientation = .portrait
    }

    /// From the start screen into the workspace, and there to its first tab.
    private func openWeather() {
        starting("Weather").tap()
        XCTAssertTrue(app.staticTexts["Detached"].firstMatch.waitForExistence(timeout: 5))
        shoot("workspace")
        starting("Shell").tap()
    }

    private func starting(_ text: String) -> XCUIElement { app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", text)).firstMatch }

    private func shoot(_ what: String) {
        guard let dir = ProcessInfo.processInfo.environment["SHOTS"] else { return }
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(filePath: dir).appending(path: "touch-\(what).png"))
    }

    /// A line of the terminal that has this in it.
    private func line(_ text: String) -> XCUIElement { app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", text)).firstMatch }
    private func lines(_ text: String) -> Int { app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", text)).count }
    private func key(_ name: String) -> XCUIElement { app.buttons[name].firstMatch }

    /// In the middle of the terminal.
    private func at(_ x: CGFloat, _ y: CGFloat) -> XCUICoordinate { app.coordinate(withNormalizedOffset: CGVector(dx: x, dy: y)) }

    private func gone(_ e: XCUIElement, _ why: String) { XCTAssertTrue(e.waitForNonExistence(timeout: 5), why) }

    private func openKeyboard() {
        if !app.keyboards.firstMatch.exists { at(0.6, 0.4).tap() }
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5), "a tap opens the keyboard")
    }

    func testTyping() {
        openKeyboard()
        app.keyboards.keys["l"].tap()
        app.keyboards.keys["s"].tap()
        XCTAssertTrue(line("$ ls").waitForExistence(timeout: 5))
        app.keyboards.buttons["Return"].firstMatch.tap()
        XCTAssertTrue(line("Cargo.toml").waitForExistence(timeout: 5))
        app.typeText("echo Grüße, 世界 👍🏽\n")
        XCTAssertTrue(line("世界 👍🏽").waitForExistence(timeout: 5))
        app.typeText("colors\n")
        app.typeText("ab")
        app.keyboards.keys["delete"].tap()
        XCTAssertTrue(line("$ a").waitForExistence(timeout: 5))
        shoot("typing")
        // Ctrl of the key bar, for the next key only.
        key("Ctrl").tap()
        app.keyboards.keys["u"].tap()
        app.keyboards.keys["x"].tap()
        XCTAssertTrue(line("$ x").waitForExistence(timeout: 5), "Ctrl+U emptied the line")
        key("Ctrl").tap()
        app.keyboards.keys["l"].tap()
        gone(line("Cargo.toml"), "Ctrl+L empties the screen")
    }

    /// Held, Backspace takes away more than one character, also from a line that wasn't typed on this keyboard.
    func testHoldingBackspace() {
        openKeyboard()
        let long = "echo one two three four"
        app.typeText(long)
        app.keyboards.keys["delete"].press(forDuration: 1.6)
        gone(line(long.dropLast(3).description), "what was typed goes")
        key("Ctrl").tap()
        app.keyboards.keys["u"].tap()
        app.typeText(long + "\n")
        XCTAssertTrue(line("one two three four").waitForExistence(timeout: 5))
        key("Arrow keys").coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.12)).tap()
        XCTAssertTrue(line("$ " + long).waitForExistence(timeout: 5), "the last command again")
        app.keyboards.keys["delete"].press(forDuration: 1.6)
        shoot("backspace")
        // The one that ran is still there, so the newest line counts.
        let left = app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "guest@demo")).allElementsBoundByIndex.last?.label ?? ""
        XCTAssertFalse(left.contains("one two three f"), "what came from the history goes as well: \(left)")
    }

    /// The overview of the tabs has nothing to type into.
    func testTheKeyboardGoesWithTheTerminal() {
        openKeyboard()
        app.typeText("ls")
        // Not one of the buttons on the page below.
        starting("Workspace Weather").tap()
        XCTAssertTrue(app.staticTexts["Detached"].firstMatch.waitForExistence(timeout: 5))
        gone(app.keyboards.firstMatch, "no keyboard over the tabs")
        shoot("overview")
    }

    func testScrolling() {
        openKeyboard()
        for _ in 0..<9 { app.typeText("help\n") }
        app.typeText("cat README.md\n")
        gone(line("This is a demo"), "it has scrolled away")
        at(0.5, 0.2).press(forDuration: 0.05, thenDragTo: at(0.5, 0.42))
        at(0.5, 0.2).press(forDuration: 0.05, thenDragTo: at(0.5, 0.42))
        app.swipeDown(velocity: .fast)
        XCTAssertTrue(line("This is a demo").waitForExistence(timeout: 5), "the first line again")
        shoot("scrolled")
        // Typing goes back to the newest line.
        app.typeText("pwd")
        XCTAssertTrue(line("$ pwd").waitForExistence(timeout: 5))
    }

    func testSelecting() {
        let word = line("This is a demo")
        word.coordinate(withNormalizedOffset: CGVector(dx: 0.02, dy: 0.5)).withOffset(CGVector(dx: 8, dy: 0)).press(forDuration: 0.9)
        let copy = app.menuItems["Copy"].firstMatch
        XCTAssertTrue(copy.waitForExistence(timeout: 5), "a long press selects a word\n" + app.debugDescription)
        shoot("selected")
        copy.tap()
        gone(copy, "copied")
        openKeyboard()
        app.typeText("echo ")
        app.buttons["Terminal menu"].firstMatch.tap()
        XCTAssertTrue(app.buttons["Paste"].firstMatch.waitForExistence(timeout: 5))
        shoot("menu")
        // Behind the sheet, the key bar has one as well.
        app.buttons.matching(identifier: "Paste").allElementsBoundByIndex.first { $0.isHittable }?.tap()
        // The first time, iOS asks whether the app may.
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Allow Paste"]
        if allow.waitForExistence(timeout: 2) { allow.tap() }
        XCTAssertTrue(line("$ echo This").waitForExistence(timeout: 5), "the word was copied and pasted")
    }

    /// Runs last: the text size stays. The prompt is the line that never scrolls away.
    func testZooming() {
        let text = app.textViews["Terminal"].firstMatch
        let height = { self.line("guest@demo").frame.height }
        let before = height()
        text.pinch(withScale: 6, velocity: 6)
        XCTAssertTrue(line("guest@demo").waitForExistence(timeout: 5))
        shoot("pinched")
        let large = height()
        XCTAssertGreaterThan(large, before * 1.1)
        text.pinch(withScale: 0.4, velocity: -3)
        XCTAssertTrue(line("guest@demo").waitForExistence(timeout: 5))
        shoot("pinched-in")
        XCTAssertLessThan(height(), large)
    }

    func testSwipingBetweenPanesAndTabs() {
        at(0.8, 0.5).press(forDuration: 0.02, thenDragTo: at(0.15, 0.5), withVelocity: .fast, thenHoldForDuration: 0)
        XCTAssertTrue(line("test result").waitForExistence(timeout: 5), "the next pane")
        at(0.8, 0.5).press(forDuration: 0.02, thenDragTo: at(0.15, 0.5), withVelocity: .fast, thenHoldForDuration: 0)
        XCTAssertTrue(line("units.rs").waitForExistence(timeout: 5), "the next tab")
        shoot("agent")
        for _ in 0..<2 { at(0.2, 0.5).press(forDuration: 0.02, thenDragTo: at(0.85, 0.5), withVelocity: .fast, thenHoldForDuration: 0) }
        XCTAssertTrue(line("This is a demo").waitForExistence(timeout: 5), "and back")
    }

    func testKeyBar() {
        openKeyboard()
        app.typeText("ab")
        // Held, a key offers what else is on it.
        key("tab").press(forDuration: 0.9)
        shoot("held")
        key("More keys").tap()
        shoot("more-keys")
        key("Fewer keys").tap()
        XCTAssertTrue(line("$ ab").exists)
    }

    private func swipeBack() { at(0.001, 0.5).press(forDuration: 0.02, thenDragTo: at(0.9, 0.5)) }

    private func toStart() {
        swipeBack()
        // On the way there may be the workspace it was opened from.
        if app.staticTexts["Detached"].firstMatch.waitForExistence(timeout: 2) { swipeBack() }
        XCTAssertTrue(starting("Homelab").waitForExistence(timeout: 5), "from the edge, back to the start screen")
    }

    /// The swipe from the edge closes one page at a time, also those inside a screen.
    func testGoingBack() {
        toStart()
        app.buttons["Settings"].firstMatch.tap()
        let about = starting("About")
        for _ in 0..<8 where !about.isHittable { app.swipeUp() }
        about.tap()
        let source = starting("Source code")
        XCTAssertTrue(source.waitForExistence(timeout: 5))
        let licence = starting("Inter")
        for _ in 0..<8 where !licence.isHittable { app.swipeUp() }
        licence.tap()
        gone(source, "the licence is there")
        swipeBack()
        XCTAssertTrue(source.waitForExistence(timeout: 5), "back to About, not past it")
        swipeBack()
        gone(source, "and from there to the settings")
    }

    func testMovingAround() {
        toStart()
        shoot("home")
        openWeather()
        XCTAssertTrue(line("This is a demo").waitForExistence(timeout: 10))
        // Away and back.
        XCUIDevice.shared.press(.home)
        sleep(3)
        app.activate()
        XCTAssertTrue(line("This is a demo").waitForExistence(timeout: 10))
        openKeyboard()
        app.typeText("whoami\n")
        XCTAssertTrue(line("guest").waitForExistence(timeout: 5))
        XCUIDevice.shared.orientation = .landscapeLeft
        XCTAssertTrue(line("This is a demo").waitForExistence(timeout: 5))
        sleep(1)
        shoot("landscape")
    }
}

/// What's different where there's room: a tablet, upright and on its side.
@MainActor
final class TabletTests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() async throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "only on a tablet")
        continueAfterFailure = false
        app = XCUIApplication()
        app.launch()
        let demo = app.buttons["Look around first"]
        for _ in 0..<20 where !line("$").exists {
            if demo.exists { demo.tap() } else if starting("Weather").exists {
                starting("Weather").tap()
                if app.staticTexts["Detached"].firstMatch.waitForExistence(timeout: 5) { starting("Shell").tap() }
            }
            sleep(1)
        }
        XCTAssertTrue(line("This is a demo").waitForExistence(timeout: 20), app.debugDescription)
        dismissNotice(app)
    }

    override func tearDown() async throws { XCUIDevice.shared.orientation = .portrait }

    private func starting(_ text: String) -> XCUIElement { app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", text)).firstMatch }
    private func line(_ text: String) -> XCUIElement { app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", text)).firstMatch }
    private func key(_ name: String) -> XCUIElement { app.buttons[name].firstMatch }
    private func at(_ x: CGFloat, _ y: CGFloat) -> XCUICoordinate { app.coordinate(withNormalizedOffset: CGVector(dx: x, dy: y)) }

    private func shoot(_ what: String) {
        sleep(1)
        guard let dir = ProcessInfo.processInfo.environment["SHOTS"] else { return }
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(filePath: dir).appending(path: "tablet-\(what).png"))
    }

    private func openKeyboard() {
        if !app.keyboards.firstMatch.exists { at(0.6, 0.3).tap() }
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5), "a tap opens the keyboard")
    }

    /// The command field and what its buttons open, all with the keyboard where it is.
    func testComposing() {
        openKeyboard()
        key("Compose").tap()
        let send = key("Send")
        XCTAssertTrue(send.waitForExistence(timeout: 5))
        XCTAssertTrue(key("Compose").isSelected, "the key says that it's open")
        let old = key("Sent before")
        old.tap()
        XCTAssertTrue(app.buttons["Nothing sent yet"].firstMatch.waitForExistence(timeout: 5))
        shoot("history-empty")
        at(0.5, 0.2).tap()
        app.typeText("echo one")
        send.tap()
        XCTAssertTrue(line("$ echo one").waitForExistence(timeout: 5))
        old.tap()
        XCTAssertTrue(app.buttons["echo one"].firstMatch.waitForExistence(timeout: 5))
        shoot("history")
        app.buttons["echo one"].firstMatch.tap()
        sleep(1)
        let before = send.frame.midY
        key("Hide the text").tap()
        for _ in 0..<5 { XCTAssertEqual(send.frame.midY, before, accuracy: 60, "the field stays where it is") }
        app.typeText(" two")
        shoot("hidden")
        key("Show the text").tap()
        for _ in 0..<5 { XCTAssertEqual(send.frame.midY, before, accuracy: 60, "the field stays where it is") }
        app.typeText(" three")
        send.tap()
        XCTAssertTrue(line("$ echo one two three").waitForExistence(timeout: 5), "nothing typed was lost")
        key("Compose").tap()
        XCTAssertTrue(send.waitForNonExistence(timeout: 5))
    }

    func testMoreKeysAndSnippets() {
        openKeyboard()
        sleep(1)
        let place = key("Ctrl").frame
        key("More keys").tap()
        shoot("more-keys")
        XCTAssertEqual(key("Ctrl").frame.minY, place.minY, accuracy: 1, "more rows come above, the others stay")
        key("Fewer keys").tap()
        sleep(1)
        key("Snippets").tap()
        let search = app.textFields["Search snippets"].firstMatch
        XCTAssertTrue(search.waitForExistence(timeout: 5))
        if !app.keyboards.firstMatch.exists { search.tap() }
        app.typeText("a")
        shoot("snippets")
        XCTAssertTrue(app.keyboards.firstMatch.exists)
        let field = search.frame
        at(0.5, 0.55).press(forDuration: 0.05, thenDragTo: at(0.5, 0.45))
        sleep(1)
        XCTAssertTrue(app.keyboards.firstMatch.exists, "looking through the list leaves the keyboard")
        XCTAssertEqual(search.frame.minY, field.minY, accuracy: 1)
        key("Close the snippets").tap()
    }

    func testReadingOutput() {
        openKeyboard()
        app.typeText("help\n")
        app.buttons["Terminal menu"].firstMatch.tap()
        let read = starting("Read last output")
        XCTAssertTrue(read.waitForExistence(timeout: 5))
        shoot("menu")
        read.tap()
        XCTAssertTrue(key("Find").waitForExistence(timeout: 5))
        key("Find").tap()
        shoot("output")
        // From one edge to the other, not a column in the middle.
        // (The pages it covers have a "Back" and a "More" too.)
        let title = app.staticTexts["Output"].firstMatch.frame
        XCTAssertLessThan(title.minX, 150)
        let more = app.buttons.matching(identifier: "More").allElementsBoundByIndex.map(\.frame)
        XCTAssertTrue(more.contains { $0.maxX > app.frame.width - 40 }, "\(more)")
    }

    func testMovingBetweenPlaces() {
        for side in [UIDeviceOrientation.portrait, .landscapeLeft] {
            XCUIDevice.shared.orientation = side
            sleep(2)
            let name = side == .portrait ? "upright" : "side"
            openKeyboard()
            // Not one of the buttons on the page below.
            starting("Workspace Weather").tap()
            XCTAssertTrue(app.keyboards.firstMatch.waitForNonExistence(timeout: 5), "no keyboard over the tabs")
            for _ in 0..<4 where !key("Hosts").isHittable {
                at(0.001, 0.5).press(forDuration: 0.02, thenDragTo: at(0.9, 0.5))
                sleep(1)
            }
            key("Home").tap()
            sleep(2)
            key("Hosts").tap()
            shoot("hosts-\(name)")
            key("Home").tap()
            sleep(2)
            key("Hosts").tap()
            sleep(2)
            key("SSH keys").tap()
            sleep(2)
            key("Add a host").tap()
            sleep(2)
            starting("Scan a code").tap()
            shoot("scan-\(name)")
            key("Settings").tap()
            sleep(2)
            key("Home").tap()
            sleep(2)
            starting("Weather").tap()
            sleep(2)
            starting("Shell").tap()
            sleep(2)
        }
    }
}
