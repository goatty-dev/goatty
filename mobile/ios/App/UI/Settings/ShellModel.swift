import SwiftUI

// What a host's shells are set up with, as data like the app's own settings.
// Names and their order are those of goatty on a computer.

enum ShellPage: String, CaseIterable, Hashable {
    case shell, environment, history

    var title: String {
        switch self {
        case .shell: "Shell"
        case .environment: "Environment"
        case .history: "History"
        }
    }

    var icon: Icon {
        switch self {
        case .shell: .shell
        case .environment: .variable
        case .history: .history
        }
    }

    var summary: String {
        switch self {
        case .shell: "zsh, editor, startup files"
        case .environment: "Folders for programs, variables"
        case .history: "What is kept, and finding it"
        }
    }

    /// Goatty's names for it.
    var about: [String] {
        switch self {
        case .shell: ["shell.", "restore.", "wsl."]
        case .environment: []
        case .history: ["history."]
        }
    }

    /// `only`: the page changes what all synced hosts share, but some settings
    /// belong to one computer. They're set for this one, and say so.
    func sections(_ windows: Bool, only: String?) -> [SettingsSection<HostConfig>] {
        let all = sections(windows)
        guard let only else { return all }
        let here = all.flatMap { $0.settings }.filter { ShellPage.ONE_COMPUTER.contains($0.title) }
        var rest = all
            .map { section in SettingsSection(section.title, section.settings.filter { !ShellPage.ONE_COMPUTER.contains($0.title) }) }
            .filter { !$0.settings.isEmpty }
        if !here.isEmpty { rest.append(SettingsSection("Only on \(only)", here)) }
        return rest
    }

    /// `windows`: PowerShell has some of them only, or by other names.
    func sections(_ windows: Bool) -> [SettingsSection<HostConfig>] {
        switch self {
        case .shell: shellSections(windows)
        case .environment: environmentSections(windows)
        case .history: historySections()
        }
    }

    /// What hosts never share, like `HostSettings::MACHINE` in goatty.
    static let ONE_COMPUTER: Set<String> = [
        "Shell", "Editor", "Run my .zshenv and .zprofile", "Also run my .zshrc", "Also run my profile", "Your folders", "Bring in what they set up", "Bring in what your profile sets up", "Files to read", "Leave out",
    ]

    /// Everything else is about goatty's own setup.
    static func managed(_ windows: Bool) -> ToggleSetting<HostConfig> {
        ToggleSetting<HostConfig>(
            windows ? "Use goatty's setup for PowerShell" : "Use goatty's setup for zsh", "Plugins, prompt and history search", words: "managed framework oh-my-zsh", at: \.managed
        )
    }
}

private let windowsShells: [Option<String?>] = [
    Option(nil, "Automatic", "PowerShell 7 if installed"),
    Option("pwsh.exe", "PowerShell 7"),
    Option("powershell.exe", "Windows PowerShell"),
    Option("cmd.exe", "Command Prompt"),
]

private let unixShells: [Option<String?>] = [
    Option(nil, "Automatic", "zsh if it's installed, else your login shell"),
    Option("zsh", "zsh"),
    Option("bash", "bash"),
    Option("fish", "fish"),
]

private let editors: [Option<String?>] = [
    Option(nil, "From my environment"),
    Option("vim", "Vim"),
    Option("nvim", "Neovim"),
    Option("nano", "Nano"),
    Option("micro", "Micro"),
    Option("hx", "Helix"),
    Option("code --wait", "VS Code"),
]

private func shellFeatures(_ windows: Bool) -> [Setting<HostConfig>] {
    var all: [Setting<HostConfig>] = [
        ToggleSetting<HostConfig>("Shell integration", "To find commands and copy output", words: "osc 133 osc 7 prompt marks directory", at: \.integration),
        ToggleSetting<HostConfig>("Suggest fixes for typos", "Asks before it runs a close match", words: "typo spelling autocorrect not found", at: \.correctCommands),
    ]
    if !windows {
        all.append(ToggleSetting<HostConfig>("Highlight pasted text", "Until the next key", words: "paste reverse video", at: \.highlightPaste))
    }
    all.append(WordsSetting<HostConfig>("Editor", editors, ask: "A program and its arguments", placeholder: "vim", words: "git commit crontab visual", at: \.editor))
    return all
}

private func existingSetup(_ windows: Bool) -> [Setting<HostConfig>] {
    var all: [Setting<HostConfig>] = []
    if !windows {
        all.append(ToggleSetting<HostConfig>("Run my .zshenv and .zprofile", "Your environment", words: "startup files advanced", at: \.userEnv))
    }
    all.append(ToggleSetting<HostConfig>(
        windows ? "Also run my profile" : "Also run my .zshrc", "For functions and key bindings", words: "startup files dotfiles profile advanced", at: \.userRc
    ))
    all.append(LinkSetting<HostConfig>("Copy your aliases", .tag, .foundAliases, words: "import take over zshrc bashrc", now: { _ in "Once, from your startup files" }))
    return all
}

private func afterReboot() -> [Setting<HostConfig>] {
    [
        ToggleSetting<HostConfig>("Open shells again", "In their folders, with their output", words: "restore sessions restart", at: \.restoreSessions),
        ToggleSetting<HostConfig>("Continue coding agents", "With their conversation", words: "restore claude codex resume", at: \.restoreAgents),
        LinkSetting<HostConfig>("Agent hooks", .bot, .agentHooks, words: "claude codex copilot opencode resume conversation session", now: { _ in "So that exactly theirs continues" }),
        TextsSetting<HostConfig>("Start again", "Programs that may start by themselves", add: "Add a program", placeholder: "htop", words: "restore programs restart", at: \.restorePrograms),
    ]
}

private func wsl() -> [Setting<HostConfig>] {
    let minutes: [UInt32] = [1, 5, 15, 30, 60]
    let choices: [Option<UInt32>] = minutes.map { Option($0, $0 == 1 ? "1 minute" : "\($0) minutes") }
    return [
        ToggleSetting<HostConfig>("Let WSL stop when idle", "When nothing runs in it", words: "linux subsystem memory", at: \.wslRelease),
        PickSetting<HostConfig, UInt32>("After", choices, words: "wsl idle", other: { "\($0) minutes" }, at: \.wslIdleMinutes),
    ]
}

private func shellSections(_ windows: Bool) -> [SettingsSection<HostConfig>] {
    let top: [Setting<HostConfig>] = [
        WordsSetting<HostConfig>("Shell", windows ? windowsShells : unixShells, ask: "A path or a name on PATH", placeholder: "/usr/bin/zsh", words: "program bash fish powershell", at: \.program),
        ShellPage.managed(windows),
    ]
    var all: [SettingsSection<HostConfig>] = [
        SettingsSection(nil, top),
        SettingsSection("Features", shellFeatures(windows)),
        SettingsSection(windows ? "Your PowerShell profile" : "Your existing setup", existingSetup(windows)),
        SettingsSection("After a reboot", afterReboot()),
    ]
    if windows { all.append(SettingsSection("WSL", wsl())) }
    return all
}

private func environmentSections(_ windows: Bool) -> [SettingsSection<HostConfig>] {
    let folders: [Setting<HostConfig>] = [
        LinkSetting<HostConfig>("Your folders", .folderOpen, .folders, words: "path bin directory programs", now: { c in
            count(c.path.count, what: "folder", none: "Programs in them work everywhere")
        }),
    ]
    var startup: [Setting<HostConfig>] = [
        ToggleSetting<HostConfig>(
            windows ? "Bring in what your profile sets up" : "Bring in what they set up", "PATH folders and variables", words: "import zshrc bashrc profile dotfiles", at: \.`import`
        ),
    ]
    if !windows {
        let files: [Option<StartupFiles>] = [Option(.auto, "Automatic", "Your login shell's"), Option(.zsh, "zsh"), Option(.bash, "bash")]
        startup.append(PickSetting<HostConfig, StartupFiles>("Files to read", files, words: "import from startup", at: \.importFrom))
    }
    startup.append(TextsSetting<HostConfig>("Leave out", "Variables that aren't brought in", add: "Add a variable", placeholder: "FZF_DEFAULT_OPTS", words: "skip variables env export", at: \.skipVars))
    return [
        SettingsSection(nil, folders),
        SettingsSection(windows ? "From your profile" : "From your startup files", startup),
    ]
}

private func historySections() -> [SettingsSection<HostConfig>] {
    let sizes: [UInt32] = [1_000, 10_000, 50_000, 100_000, 500_000]
    let choices: [Option<UInt32>] = sizes.map { Option($0, thousands($0)) }
    let all: [Setting<HostConfig>] = [
        PickSetting<HostConfig, UInt32>("Commands to keep", choices, words: "size length histsize", other: { thousands($0) }, at: \.historySize),
        ToggleSetting<HostConfig>("Skip duplicates", "A command that repeats the one before", words: "dedupe repeat", at: \.historyNoDuplicates),
        ToggleSetting<HostConfig>("Skip commands after a space", "For those with a secret in them", words: "ignore space private", at: \.historyNoSpace),
        ToggleSetting<HostConfig>("Share between running shells", "New commands show up in other tabs", words: "sync tabs", at: \.historyShared),
    ]
    return [SettingsSection(nil, all)]
}

private func thousands(_ n: UInt32) -> String { Int(n).formatted(.number.locale(Locale(identifier: "en_US"))) }

/// `3 folders`, or `none`.
func count(_ n: Int, what: String, none: String) -> String {
    switch n {
    case 0: none
    case 1: "1 \(what)"
    default: "\(n) \(what)s"
    }
}
