package dev.goatty.mobile.ui.settings

import androidx.annotation.DrawableRes
import dev.goatty.mobile.R
import dev.goatty.mobile.core.HostConfig
import dev.goatty.mobile.core.StartupFiles
import dev.goatty.mobile.ui.Option
import dev.goatty.mobile.ui.Screen
import java.nio.file.Files

/*
 * What a host's shells are set up with, as data like the app's own settings.
 * Names and their order are those of goatty on a computer.
 */

private fun section(title: String?, vararg settings: Setting<HostConfig>?) = Section(title, settings.filterNotNull())

enum class ShellPage(val title: String, @param:DrawableRes val icon: Int, val summary: String, /** Goatty's names for it. */ val about: List<String>) {
    SHELL("Shell", R.drawable.ic_shell, "zsh, editor, startup files", listOf("shell.", "restore.", "wsl.")),
    ENVIRONMENT("Environment", R.drawable.ic_variable, "Folders for programs, variables", emptyList()),
    HISTORY("History", R.drawable.ic_history, "What is kept, and finding it", listOf("history.")),
    ;

    /**
     * [only]: the page changes what all synced hosts share, but some settings
     * belong to one computer. They're set for this one, and say so.
     */
    fun sections(windows: Boolean, only: String?): List<Section<HostConfig>> {
        val all = sections(windows)
        if (only == null) return all
        val (here, shared) = all.flatMap { it.settings }.partition { it.title in ONE_COMPUTER }
        val rest = all.map { s -> Section(s.title, s.settings.filter { it in shared }) }.filter { it.settings.isNotEmpty() }
        return if (here.isEmpty()) rest else rest + Section("Only on $only", here)
    }

    /** [windows]: PowerShell has some of them only, or by other names. */
    fun sections(windows: Boolean): List<Section<HostConfig>> = when (this) {
        SHELL -> listOf(
            section(
                null,
                Words(
                    "Shell",
                    if (windows) listOf(
                        Option(null, "Automatic", "PowerShell 7 if installed"), Option("pwsh.exe", "PowerShell 7"), Option("powershell.exe", "Windows PowerShell"), Option("cmd.exe", "Command Prompt"),
                    ) else listOf(Option(null, "Automatic", "zsh if it's installed, else your login shell"), Option("zsh", "zsh"), Option("bash", "bash"), Option("fish", "fish")),
                    "A path or a name on PATH", "/usr/bin/zsh", "program bash fish powershell", { it.program },
                ) { copy(program = it) },
                managed(windows),
            ),
            section(
                "Features",
                Toggle("Shell integration", "To find commands and copy output", "osc 133 osc 7 prompt marks directory", { it.integration }) { copy(integration = it) },
                Toggle("Suggest fixes for typos", "Asks before it runs a close match", "typo spelling autocorrect not found", { it.correctCommands }) { copy(correctCommands = it) },
                Toggle<HostConfig>("Highlight pasted text", "Until the next key", "paste reverse video", { it.highlightPaste }) { copy(highlightPaste = it) }.takeIf { !windows },
                Words(
                    "Editor",
                    listOf(
                        Option(null, "From my environment"), Option("vim", "Vim"), Option("nvim", "Neovim"), Option("nano", "Nano"), Option("micro", "Micro"), Option("hx", "Helix"),
                        Option("code --wait", "VS Code"),
                    ),
                    "A program and its arguments", "vim", "git commit crontab visual", { it.editor },
                ) { copy(editor = it) },
            ),
            section(
                if (windows) "Your PowerShell profile" else "Your existing setup",
                Toggle<HostConfig>("Run my .zshenv and .zprofile", "Your environment", "startup files advanced", { it.userEnv }) { copy(userEnv = it) }.takeIf { !windows },
                Toggle(
                    if (windows) "Also run my profile" else "Also run my .zshrc", "For functions and key bindings", "startup files dotfiles profile advanced", { it.userRc },
                ) { copy(userRc = it) },
                Link<HostConfig>("Copy your aliases", R.drawable.ic_tag, Screen.FoundAliases, "import take over zshrc bashrc") { "Once, from your startup files" },
            ),
            section(
                "After a reboot",
                Toggle("Open shells again", "In their folders, with their output", "restore sessions restart", { it.restoreSessions }) { copy(restoreSessions = it) },
                Toggle("Continue coding agents", "With their conversation", "restore claude codex resume", { it.restoreAgents }) { copy(restoreAgents = it) },
                Link<HostConfig>("Agent hooks", R.drawable.ic_bot, Screen.AgentHooks, "claude codex copilot opencode resume conversation session") { "So that exactly theirs continues" },
                Texts(
                    "Start again", "Programs that may start by themselves", "Add a program", "htop", "restore programs restart", { it.restorePrograms },
                ) { copy(restorePrograms = it) },
            ),
        ) + if (!windows) emptyList() else listOf(
            section(
                "WSL",
                Toggle("Let WSL stop when idle", "When nothing runs in it", "linux subsystem memory", { it.wslRelease }) { copy(wslRelease = it) },
                Pick(
                    "After", listOf(1u, 5u, 15u, 30u, 60u).map { Option(it, if (it == 1u) "1 minute" else "$it minutes") }, "wsl idle", other = { "$it minutes" }, get = { it.wslIdleMinutes },
                ) { copy(wslIdleMinutes = it) },
            ),
        )
        ENVIRONMENT -> listOf(
            section(null, Link("Your folders", R.drawable.ic_folder_open, Screen.Folders, "path bin directory programs") { c -> count(c.path.size, "folder", "Programs in them work everywhere") }),
            section(
                if (windows) "From your profile" else "From your startup files",
                Toggle(
                    if (windows) "Bring in what your profile sets up" else "Bring in what they set up", "PATH folders and variables", "import zshrc bashrc profile dotfiles", { it.import },
                ) { copy(import = it) },
                Pick<HostConfig, StartupFiles>(
                    "Files to read",
                    listOf(
                        Option(StartupFiles.AUTO, "Automatic", "Your login shell's"), Option(StartupFiles.ZSH, "zsh"), Option(StartupFiles.BASH, "bash"),
                    ),
                    "import from startup", get = { it.importFrom },
                ) { copy(importFrom = it) }.takeIf { !windows },
                Texts("Leave out", "Variables that aren't brought in", "Add a variable", "FZF_DEFAULT_OPTS", "skip variables env export", { it.skipVars }) { copy(skipVars = it) },
            ),
        )
        HISTORY -> listOf(
            section(
                null,
                Pick(
                    "Commands to keep", listOf(1_000u, 10_000u, 50_000u, 100_000u, 500_000u).map { Option(it, thousands(it)) },
                    "size length histsize", other = ::thousands, get = { it.historySize },
                ) { copy(historySize = it) },
                Toggle("Skip duplicates", "A command that repeats the one before", "dedupe repeat", { it.historyNoDuplicates }) { copy(historyNoDuplicates = it) },
                Toggle("Skip commands after a space", "For those with a secret in them", "ignore space private", { it.historyNoSpace }) { copy(historyNoSpace = it) },
                Toggle("Share between running shells", "New commands show up in other tabs", "sync tabs", { it.historyShared }) { copy(historyShared = it) },
            ),
        )
    }

    companion object {
        /** What hosts never share, like `HostSettings::MACHINE` in goatty. */
        val ONE_COMPUTER = setOf(
            "Shell", "Editor", "Run my .zshenv and .zprofile", "Also run my .zshrc", "Also run my profile", "Your folders", "Bring in what they set up", "Bring in what your profile sets up", "Files to read", "Leave out",
        )

        /** Everything else is about goatty's own setup. */
        fun managed(windows: Boolean) = Toggle<HostConfig>(
            if (windows) "Use goatty's setup for PowerShell" else "Use goatty's setup for zsh", "Plugins, prompt and history search", "managed framework oh-my-zsh", { it.managed },
        ) { copy(managed = it) }
    }
}

private fun thousands(n: UInt) = "%,d".format(java.util.Locale.ROOT, n.toLong())

/** `3 folders`, or [none]. */
internal fun count(n: Int, what: String, none: String) = when (n) {
    0 -> none
    1 -> "1 $what"
    else -> "$n ${what}s"
}
