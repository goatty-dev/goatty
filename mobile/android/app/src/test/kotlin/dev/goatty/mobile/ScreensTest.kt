package dev.goatty.mobile

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import com.github.takahirom.roborazzi.captureScreenRoboImage
import com.github.takahirom.roborazzi.ExperimentalRoborazziApi
import androidx.compose.ui.test.junit4.v2.createComposeRule
import dev.goatty.mobile.core.App
import dev.goatty.mobile.core.AppConfig
import dev.goatty.mobile.core.DaemonProblem
import dev.goatty.mobile.core.FailureKind
import dev.goatty.mobile.core.Host
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.InputMode
import dev.goatty.mobile.core.InstallStep
import dev.goatty.mobile.core.KeyHome
import dev.goatty.mobile.core.LinkTarget
import dev.goatty.mobile.core.LoginWay
import dev.goatty.mobile.core.ModifierState
import dev.goatty.mobile.core.ModifierStates
import dev.goatty.mobile.core.PaneLink
import dev.goatty.mobile.core.PaneView
import dev.goatty.mobile.core.PasteWarning
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.ProgramReport
import dev.goatty.mobile.core.ProgramState
import dev.goatty.mobile.core.Question
import dev.goatty.mobile.core.QuestionField
import dev.goatty.mobile.core.QuestionKind
import dev.goatty.mobile.core.SessionView
import dev.goatty.mobile.core.SshKey
import dev.goatty.mobile.ui.GoattyTheme
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.hosts.ComputerActions
import dev.goatty.mobile.ui.hosts.ComputerPage
import dev.goatty.mobile.ui.hosts.ComputersPage
import dev.goatty.mobile.ui.hosts.QuestionDialog
import dev.goatty.mobile.ui.keys.KeyPage
import dev.goatty.mobile.ui.keys.KeysPage
import dev.goatty.mobile.ui.settings.SettingsPage
import dev.goatty.mobile.ui.settings.ThemesPage
import dev.goatty.mobile.ui.terminal.ComposerBox
import dev.goatty.mobile.ui.terminal.KeyBar
import dev.goatty.mobile.ui.terminal.LinkBar
import dev.goatty.mobile.ui.terminal.LinkContent
import dev.goatty.mobile.ui.terminal.PasteDialog
import dev.goatty.mobile.ui.terminal.Sheet
import dev.goatty.mobile.ui.terminal.Strip
import dev.goatty.mobile.ui.terminal.TerminalMenu
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.nio.file.Files

/** Pictures of the screens, with the real core's themes and settings. */
@OptIn(ExperimentalRoborazziApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-420dpi", application = android.app.Application::class)
class ScreensTest {
    @get:Rule val compose = createComposeRule()
    private lateinit var app: App

    @Before
    fun start() {
        app = App(AppConfig(Files.createTempDirectory("core").toString(), "Test phone"), QuietPlatform)
    }

    private fun shoot(name: String, light: Boolean = false, content: @Composable () -> Unit) {
        if (light) app.setSettings(app.settings().copy(theme = app.themes().first { !it.dark }.id))
        val colors = app.colors()
        compose.setContent { GoattyTheme(colors) { Surface(color = goatty.bg.c) { content() } } }
        compose.waitForIdle()
        captureScreenRoboImage("build/screens/$name.png")
    }

    private val devbox = Host("a", "devbox", "devbox.example.org", 22u, "me", "k", null, false, null, 20uL)
    private val nas = Host("b", "", "192.168.1.20", 2222u, "admin", null, null, true, null, 10uL)

    private fun session(id: Int, title: String, process: String, cwd: String, attached: Int = 0, pane: ULong? = null) =
        SessionView(id.toULong(), title, cwd, process, 80u, 24u, attached.toUInt(), 0uL, pane)

    private val sessions = listOf(
        session(3, "claude: fix the tests", "claude", "/home/me/code/goatty", pane = 1uL),
        session(2, "nvim src/main.rs", "nvim", "/home/me/code/goatty-mobile", attached = 1),
        session(1, "htop", "htop", "/home/me"),
    )

    private fun view(host: Host, phase: Phase, sessions: List<SessionView> = emptyList(), update: Boolean = false, login: LoginWay? = LoginWay.KEY) =
        HostView(host, phase, "devbox", "linux", "0.4.6", update, 38u, login, sessions, 1uL)

    private fun pane(id: Int, title: String, link: PaneLink = PaneLink.Connected, state: ProgramState? = null, watching: Boolean = false) = PaneView(
        id.toULong(), "a", id.toULong(), title, "zsh", "/home/me/code", link, watching, 120u, 40u, "main",
        state?.let { ProgramReport("claude", it, null, null, null) }, true, true, false,
    )

    @Test fun welcome() = shoot("welcome") { ComputersPage(emptyList(), emptyList()) }

    @Test fun computers() = shoot("computers") {
        ComputersPage(
            listOf(view(devbox, Phase.Connected, sessions), view(nas, Phase.Idle)),
            listOf(pane(1, "claude: fix the tests", state = ProgramState.BLOCKED), pane(2, "zsh")),
        )
    }

    @Test fun computersLight() = shoot("computers-light", light = true) {
        ComputersPage(listOf(view(devbox, Phase.Connected, sessions), view(nas, Phase.Failed("No route to host", FailureKind.NETWORK))), emptyList())
    }

    @Test fun computer() = shoot("computer") { ComputerPage(view(devbox, Phase.Connected, sessions, update = true), false, ComputerActions()) }

    @Test fun computerKeyOffer() = shoot("computer-key") { ComputerPage(view(nas, Phase.Connected), false, ComputerActions()) }

    @Test fun computerKeyRefused() = shoot("computer-key-refused") { ComputerPage(view(devbox, Phase.Connected, login = LoginWay.PASSWORD), false, ComputerActions()) }

    @Test fun hostKeyChanged() = shoot("host-key-changed") { ComputerPage(view(devbox, Phase.Failed("", FailureKind.HOST_KEY_CHANGED)), false, ComputerActions()) }

    @Test fun install() = shoot("install") { ComputerPage(view(devbox, Phase.NeedsDaemon(DaemonProblem.NotInstalled, "Linux x86_64", 9_400_000uL)), false, ComputerActions()) }

    @Test fun tooOld() = shoot("too-old") { ComputerPage(view(devbox, Phase.NeedsDaemon(DaemonProblem.TooOld("0.3.1"), "Linux x86_64", 9_400_000uL)), false, ComputerActions()) }

    @Test fun installing() = shoot("installing") { ComputerPage(view(devbox, Phase.Installing(InstallStep.UPLOAD, 4_000_000uL, 9_400_000uL)), false, ComputerActions()) }

    @Test fun hostKey() = shoot("host-key") {
        QuestionDialog(Question(1uL, "a", "me@devbox.example.org:22", QuestionKind.HostKey("ssh-ed25519", "SHA256:uNiVztksCsDhcc0u9e8BrGKvkZ1ptIXTYTa3P1ZXbKs", false)), "devbox") { _, _, _ -> }
    }

    @Test fun login() = shoot("login") {
        QuestionDialog(Question(1uL, "a", "me@devbox.example.org:22", QuestionKind.Login("", "", listOf(QuestionField("Password:", false)), true, true)), "devbox") { _, _, _ -> }
    }

    private val key = SshKey(
        "k", "Pixel 9", "ecdsa-sha2-nistp256",
        "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBExampleExampleExampleExampleExampleExampleExampleExampleExampleExample= Pixel 9",
        "SHA256:uNiVztksCsDhcc0u9e8BrGKvkZ1ptIXTYTa3P1ZXbKs", KeyHome.HARDWARE, 0uL,
    )

    @Test fun keys() = shoot("keys") { KeysPage(listOf(key, key.copy(id = "l", name = "Old laptop", algorithm = "ssh-ed25519", home = KeyHome.VAULT))) }

    @Test fun key() = shoot("key") { KeyPage(key, listOf("devbox")) }

    @Test fun settings() = shoot("settings") { SettingsPage(app.settings(), "goatty") }

    @Test fun themes() = shoot("themes") { ThemesPage(app.settings(), app.themes()) }

    private val off = ModifierStates(ModifierState.OFF, ModifierState.OFF, ModifierState.OFF, ModifierState.OFF)

    @Test fun terminalParts() = shoot("terminal-parts") {
        Column(Modifier.fillMaxWidth()) {
            val panes = listOf(pane(1, "claude: fix the tests", state = ProgramState.BLOCKED), pane(2, "zsh"), pane(3, "nvim main.rs"))
            Strip(panes, 2uL)
            LinkBar(pane(1, "x", PaneLink.Reconnecting), view(devbox, Phase.Reconnecting("No answer for 20 s")))
            LinkBar(pane(1, "x", watching = true), view(devbox, Phase.Connected))
            LinkBar(pane(1, "x", PaneLink.NeedsUser), view(devbox, Phase.NeedsUser("")))
            LinkBar(pane(1, "x", PaneLink.Exited(1u)), view(devbox, Phase.Connected))
            LinkBar(pane(1, "x", PaneLink.Lost("This session is gone.")), view(devbox, Phase.Connected))
            ComposerBox(TextFieldState("Rename the function and\nrun the tests again"), false, true, "Message to claude")
            KeyBar(app.keyLayout(), app.programRow("nvim"), off.copy(ctrl = ModifierState.ONCE, alt = ModifierState.LOCKED), app.settings(), { _, _ -> }, { _, _, _ -> }, startOpen = true)
            KeyBar(app.keyLayout(), null, off, app.settings(), { _, _ -> }, { _, _, _ -> })
        }
    }

    @Test fun menu() = shoot("menu") { Column { TerminalMenu(pane(1, "zsh"), false, 12f, InputMode.DIRECT, true) } }

    @Test fun paste() = shoot("paste") {
        PasteDialog(Sheet.Paste("curl -fsSL https://example.org/install.sh | \\\n  sh\u200b\n", listOf(PasteWarning.RunsCommands(1u), PasteWarning.DownloadToShell, PasteWarning.HiddenCharacters(1u))))
    }

    @Test fun link() = shoot("link") { Column { LinkContent(LinkTarget.Remote("/home/me/code/goatty/src/main.rs", 12u, null, false, 18_400uL, true)) } }
}
