import XCTest
@testable import Goatty

final class NamesTests: XCTestCase {
    private let branch = "\u{E0A0}"
    private let folder = "\u{F07C}"
    private let linux = "\u{F033D}" // from the supplementary private use area

    private func gone(_ titles: [String], cwd: String? = "/home/dev/code/api", file: StaticString = #filePath, line: UInt = #line) {
        for title in titles {
            let name = cleanName(title, cwd: cwd)
            XCTAssertNil(name, "[\(title)] gave \(name ?? "")", file: file, line: line)
        }
    }

    private func kept(_ titles: [String], cwd: String? = "/home/dev/code/api", file: StaticString = #filePath, line: UInt = #line) {
        for title in titles { XCTAssertEqual(cleanName(title, cwd: cwd), title, file: file, line: line) }
    }

    func testPromptsAreNoNames() {
        gone(["", "   ", "❯", "$", "λ", "➜ ", "~", "~/", "/", "~/code/api", "/srv/www", "~/My Projects/site", "…/web/src", "C:\\Users\\me"])
        gone(["dev@testhost", "dev@testhost:~", "dev@testhost: ~/code/api", "dev@testhost:~/code$", "[dev@testhost api]$", "root@10.0.0.1:/etc#"])
        gone(["~/code/api ❯", "❯ ~/code/api", "\(folder) ~/code/api \(branch) main", "\(linux) dev  \(folder) ~/code  \(branch) main ✗ ❯", "\(folder) api \(branch) main"])
        gone(["~/code/api on main", "~/code/api on \(branch) main via 🐹 v1.22", "api on \(branch) main [!?] took 3s", "➜  api git:(main) ✗", "web git:(main)"])
        gone(["╭─ ~/code/api\n╰─❯ ", "~/code/api\n❯", "✗", "\(branch)", "\u{7}\u{1b}"])
    }

    func testWhatRunsIsFoundInThem() {
        XCTAssertEqual(cleanName("❯ vim notes.md"), "vim notes.md")
        XCTAssertEqual(cleanName("~/code/api \(branch) main\n❯ make test"), "make test")
        XCTAssertEqual(cleanName("dev@testhost:~/code$ make test"), "make test")
        XCTAssertEqual(cleanName("dev@testhost: vim notes.md"), "vim notes.md")
        XCTAssertEqual(cleanName("$ npm run dev"), "npm run dev")
        XCTAssertEqual(cleanName("  \(folder)  cargo   build  "), "cargo build")
        XCTAssertEqual(cleanName("lazygit ❯"), "lazygit")
        XCTAssertEqual(cleanName("\u{E7A8} main.rs - nvim"), "main.rs - nvim")
        XCTAssertEqual(cleanName("\u{1b}[31mred\u{1b}[0m"), "red")
    }

    func testGoodTitlesStay() {
        kept(["notes.md (~/docs) - VIM", "✳ Fix the login test", "htop", "zsh", "C#", "100%", "#general", "50 > 40", "$HOME explained", "api", "api server", "api is down", "feature/login"])
        kept(["修正登录", "Проверка сборки", "مرحبا بالعالم", "می\u{200C}خواهم", "café naïve", "🚀 deploy", "👩‍💻", "🇩🇪 Übersetzung", "λ-calculus", "vite@5.0.1", "Is it done?", "main on fire"])
    }

    func testElseTheProgramOrTheFolder() {
        XCTAssertEqual(nameOf("Fix it", process: "claude", cwd: "/srv"), "Fix it")
        XCTAssertEqual(nameOf("~/code/api \(branch) main", process: "zsh", cwd: "/home/dev/code/api"), "zsh")
        XCTAssertEqual(nameOf("", process: "-zsh", cwd: nil), "zsh")
        XCTAssertEqual(nameOf("❯", process: "/usr/bin/node", cwd: "/srv"), "node")
        XCTAssertEqual(nameOf("❯", process: nil, cwd: "/home/dev/code/api/"), "api")
        XCTAssertEqual(nameOf(nil, process: nil, cwd: "/"), "Shell")
        XCTAssertEqual(nameOf("dev@box:~", process: nil, cwd: nil), "Shell")
    }

    func testCommandsWithoutTheirPrompt() {
        XCTAssertEqual(cleanCommand("❯ ls -la"), "ls -la")
        XCTAssertEqual(cleanCommand("\(folder) ~/code \(branch) main\n❯ ls -la"), "ls -la")
        XCTAssertEqual(cleanCommand("echo a > b # c"), "echo a > b # c")
        XCTAssertEqual(cleanCommand("$ echo 50 % 3"), "echo 50 % 3")
        XCTAssertEqual(cleanCommand("~/run.sh --all"), "~/run.sh --all")
        XCTAssertEqual(cleanCommand("dev@testhost:~/code$ make"), "make")
        XCTAssertEqual(cleanCommand("for x in a b; do\n  echo $x\ndone"), "for x in a b; do")
        XCTAssertNil(cleanCommand("\(folder) api \(branch) main"))
        XCTAssertNil(cleanCommand("❯"))
        XCTAssertNil(cleanCommand(""))
    }

    func testTextKeepsItsLines() {
        XCTAssertEqual(cleanText("\u{F00D} Build failed\u{7}\n\n  see   log"), "Build failed\nsee log")
    }

    func testMonograms() {
        XCTAssertEqual(monogram("Main"), "M")
        XCTAssertEqual(monogram("web shop two"), "WS")
        XCTAssertEqual(monogram("work-2"), "W2")
        XCTAssertEqual(monogram("修正"), "修")
        XCTAssertEqual(monogram("👩‍💻 dev"), "👩‍💻")
        XCTAssertEqual(monogram(" - "), "?")
        XCTAssertEqual(hueOf("abc"), hueOf("abc"))
    }

    func testScrollingIsNotNews() {
        let before = ["$ ls", "a", "b", ""]
        XCTAssertEqual(RowAccess.newLines(before, ["a", "b", "c", "$ "]), ["c", "$ "])
        XCTAssertEqual(RowAccess.newLines(before, before), [])
        XCTAssertEqual(RowAccess.newLines(before, ["$ ls", "a", "a", "b"]), ["a"])
    }

    private func view(_ id: String, _ name: String, _ address: String, way: Way = .goattyd, used: UInt64 = 0, computer: String, front: Bool) -> HostView {
        let host = Host(id: id, name: name, address: address, user: "me", lastUsed: used, way: way)
        return HostView(
            host: host, phase: .idle, hostname: nil, os: nil, daemonVersion: nil, updateAvailable: false, rttMs: nil, login: nil, sessions: [], sessionsAt: nil,
            computer: computer, front: front)
    }

    func testOneComputerIsThereOnce() {
        let views = [
            view("1", "box", "10.0.0.1", used: 5, computer: "1", front: false), view("3", "nas", "c", computer: "3", front: true),
            view("2", "", "box.tail1.ts.net", way: .tailscale, used: 9, computer: "1", front: true),
        ]
        XCTAssertEqual(views.computers().map(\.host.id), ["2", "3"], "in the place of the first, as the one in use")
        XCTAssertEqual(views.of("1")?.host.id, "2")
        XCTAssertNil(views.of("9"))
        XCTAssertEqual(views.map { views.nameOf($0.host) }, ["box", "nas", "box"])
        XCTAssertEqual(views.lastUsed(views[0]), 9)
        XCTAssertEqual(views.ways("2").map(views.wayName), ["SSH", "Over Tailscale"])
    }

    func testEveryHostIconIsDrawn() {
        for icon in hostIcons() where icon.name != "monitor" { XCTAssertNotEqual(hostIcon(icon.name), .monitor, icon.name) }
    }
}
