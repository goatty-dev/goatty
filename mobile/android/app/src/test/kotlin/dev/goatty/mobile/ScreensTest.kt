package dev.goatty.mobile

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.github.takahirom.roborazzi.captureScreenRoboImage
import com.github.takahirom.roborazzi.ExperimentalRoborazziApi
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import dev.goatty.mobile.core.App
import dev.goatty.mobile.core.AppConfig
import dev.goatty.mobile.core.DaemonProblem
import dev.goatty.mobile.core.FailureKind
import dev.goatty.mobile.core.Host
import dev.goatty.mobile.core.HostView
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
import dev.goatty.mobile.ui.Places
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.hosts.FormActions
import dev.goatty.mobile.ui.hosts.HostActions
import dev.goatty.mobile.ui.hosts.HostForm
import dev.goatty.mobile.ui.hosts.HostPage
import dev.goatty.mobile.ui.hosts.HomePage
import dev.goatty.mobile.ui.hosts.HostsPage
import dev.goatty.mobile.ui.hosts.QuestionDialog
import dev.goatty.mobile.ui.keys.KeyPage
import dev.goatty.mobile.ui.keys.KeysPage
import dev.goatty.mobile.ui.settings.SettingsHub
import dev.goatty.mobile.ui.settings.SettingsList
import dev.goatty.mobile.ui.settings.SettingsPage
import dev.goatty.mobile.ui.settings.ThemesPage
import dev.goatty.mobile.ui.terminal.ComposerBox
import dev.goatty.mobile.ui.terminal.KeyBar
import dev.goatty.mobile.ui.terminal.LinkBar
import dev.goatty.mobile.ui.terminal.LinkContent
import dev.goatty.mobile.ui.terminal.PasteDialog
import dev.goatty.mobile.ui.terminal.Sessions
import dev.goatty.mobile.ui.terminal.Sheet
import dev.goatty.mobile.ui.terminal.Strip
import dev.goatty.mobile.ui.terminal.TerminalMenu
import org.junit.Assert.assertEquals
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

    @Test fun welcome() = shoot("welcome") { HomePage(emptyList(), emptyList()) }

    @Test fun home() = shoot("home") {
        HomePage(
            listOf(view(devbox, Phase.Connected, sessions), view(nas, Phase.Idle)),
            listOf(pane(1, "claude: fix the tests", state = ProgramState.BLOCKED), pane(2, "zsh")),
        )
    }

    @Test fun homeLight() = shoot("home-light", light = true) {
        HomePage(listOf(view(devbox, Phase.Connected, sessions), view(nas, Phase.Failed("No route to host", FailureKind.NETWORK))), emptyList())
    }

    @Test fun host() = shoot("host") { HostPage(view(devbox, Phase.Connected, sessions, update = true), false, HostActions()) }

    @Test fun hostSessionMenu() {
        val ended = mutableListOf<ULong>()
        shoot("host-session") { HostPage(view(devbox, Phase.Connected, sessions), false, HostActions(end = { ended += it.id })) }
        compose.onNodeWithContentDescription("Options for htop").performClick()
        compose.waitForIdle()
        captureScreenRoboImage("build/screens/host-session.png")
        compose.onNodeWithText("End session").performClick()
        // It still asks.
        assertEquals(emptyList<ULong>(), ended)
        compose.onNodeWithText("End").performClick()
        assertEquals(listOf(1uL), ended)
    }

    @Test fun hostKeyOffer() = shoot("host-key-offer") { HostPage(view(nas, Phase.Connected), false, HostActions()) }

    @Test fun hostKeyRefused() = shoot("host-key-refused") { HostPage(view(devbox, Phase.Connected, login = LoginWay.PASSWORD), false, HostActions()) }

    @Test fun hostKeyChanged() = shoot("host-key-changed") { HostPage(view(devbox, Phase.Failed("", FailureKind.HOST_KEY_CHANGED)), false, HostActions()) }

    @Test fun install() = shoot("install") { HostPage(view(devbox, Phase.NeedsDaemon(DaemonProblem.NotInstalled, "Linux x86_64", 9_400_000uL)), false, HostActions()) }

    @Test fun tooOld() = shoot("too-old") { HostPage(view(devbox, Phase.NeedsDaemon(DaemonProblem.TooOld("0.3.1"), "Linux x86_64", 9_400_000uL)), false, HostActions()) }

    @Test fun installing() = shoot("installing") { HostPage(view(devbox, Phase.Installing(InstallStep.UPLOAD, 4_000_000uL, 9_400_000uL)), false, HostActions()) }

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

    private fun hosts(page: @Composable () -> Unit): @Composable () -> Unit = {
        Column {
            Box(Modifier.weight(1f)) { page() }
            Places(Screen.Hosts)
        }
    }

    @Test fun hosts() = shoot("hosts", content = hosts { HostsPage(listOf(view(devbox, Phase.Connected, sessions), view(nas, Phase.Failed("No route to host", FailureKind.NETWORK)))) })

    @Test fun hostsEmpty() = shoot("hosts-empty", content = hosts { HostsPage(emptyList()) })

    @Composable
    private fun Form(byKey: Boolean, keys: List<SshKey>, old: String? = null, advanced: Boolean = false) = HostForm(
        old, "devbox.example.org", null, "me", "22", "", byKey, keys, keys.firstOrNull()?.id, false, TextFieldState(), old != null, advanced, null, "", FormActions(),
    )

    @Test fun formPassword() = shoot("form-password") { Form(false, listOf(key)) }

    @Test fun formKey() = shoot("form-key") { Form(true, listOf(key, key.copy(id = "l", name = "Old laptop", home = KeyHome.VAULT)), old = "devbox", advanced = true) }

    @Test fun formNoKey() = shoot("form-no-key") { Form(true, emptyList()) }

    @Test fun settings() = shoot("settings") { SettingsHub(app.settings()) }

    @Test fun settingsLight() = shoot("settings-light", light = true) { SettingsHub(app.settings()) }

    private fun shoot(page: SettingsPage, light: Boolean = false) =
        shoot("settings-${page.name.lowercase()}" + if (light) "-light" else "", light) { SettingsList(page, app.settings(), app.themes()) }

    @Test fun settingsAppearance() = shoot(SettingsPage.APPEARANCE)

    @Test fun settingsAppearanceLight() = shoot(SettingsPage.APPEARANCE, light = true)

    @Test fun settingsKeyboard() = shoot(SettingsPage.KEYBOARD)

    @Test fun settingsKeyBar() = shoot(SettingsPage.KEY_BAR)

    @Test fun settingsTouch() = shoot(SettingsPage.TOUCH)

    @Test fun settingsMouse() = shoot(SettingsPage.MOUSE)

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

    @Test fun menu() = shoot("menu") { Column(Modifier.padding(top = 24.dp)) { TerminalMenu(pane(1, "zsh"), "devbox", false, 12f, true) } }

    @Test fun menuWatching() = shoot("menu-watching", light = true) { Column(Modifier.padding(top = 24.dp)) { TerminalMenu(pane(1, "zsh", watching = true).copy(lineEditing = false), "devbox", true, 12.5f, true) } }

    @Test fun switching() = shoot("sessions") {
        Column(Modifier.padding(top = 24.dp)) { Sessions(pane(3, "claude: fix the tests"), listOf(view(devbox, Phase.Connected, sessions)), listOf(pane(3, "claude: fix the tests"))) }
    }

    @Test fun paste() = shoot("paste") {
        PasteDialog(Sheet.Paste("curl -fsSL https://example.org/install.sh | \\\n  sh\u200b\n", listOf(PasteWarning.RunsCommands(1u), PasteWarning.DownloadToShell, PasteWarning.HiddenCharacters(1u))))
    }

    @Test fun link() = shoot("link") { Column { LinkContent(LinkTarget.Remote("/home/me/code/goatty/src/main.rs", 12u, null, false, 18_400uL, true)) } }
}
