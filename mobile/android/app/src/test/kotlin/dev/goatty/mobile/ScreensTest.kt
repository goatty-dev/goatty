package dev.goatty.mobile

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextReplacement
import androidx.compose.ui.unit.dp
import com.github.takahirom.roborazzi.ExperimentalRoborazziApi
import com.github.takahirom.roborazzi.captureScreenRoboImage
import dev.goatty.mobile.background.Background
import dev.goatty.mobile.core.Activity
import dev.goatty.mobile.core.Agent
import dev.goatty.mobile.core.AgentCard
import dev.goatty.mobile.core.App
import dev.goatty.mobile.core.AppConfig
import dev.goatty.mobile.core.Area
import dev.goatty.mobile.core.BackupContents
import dev.goatty.mobile.core.CardHost
import dev.goatty.mobile.core.DaemonProblem
import dev.goatty.mobile.core.DesktopSettings
import dev.goatty.mobile.core.Elsewhere
import dev.goatty.mobile.core.FailureKind
import dev.goatty.mobile.core.Host
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.InstallStep
import dev.goatty.mobile.core.KeyHome
import dev.goatty.mobile.core.LinkTarget
import dev.goatty.mobile.core.LoginWay
import dev.goatty.mobile.core.ModifierState
import dev.goatty.mobile.core.ModifierStates
import dev.goatty.mobile.core.Notice
import dev.goatty.mobile.core.NoticeKind
import dev.goatty.mobile.core.PaneLink
import dev.goatty.mobile.core.PaneSpot
import dev.goatty.mobile.core.PaneView
import dev.goatty.mobile.core.PasteWarning
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.ProgramIcon
import dev.goatty.mobile.core.ProgramReport
import dev.goatty.mobile.core.ProgramState
import dev.goatty.mobile.core.Question
import dev.goatty.mobile.core.QuestionField
import dev.goatty.mobile.core.QuestionKind
import dev.goatty.mobile.core.RunningCard
import dev.goatty.mobile.core.Saving
import dev.goatty.mobile.core.SessionView
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.core.SshKey
import dev.goatty.mobile.core.StartView
import dev.goatty.mobile.core.TabView
import dev.goatty.mobile.core.WaitsFor
import dev.goatty.mobile.core.Way
import dev.goatty.mobile.core.WorkspaceCard
import dev.goatty.mobile.core.WorkspaceHost
import dev.goatty.mobile.core.WorkspaceView
import dev.goatty.mobile.ui.Code
import dev.goatty.mobile.ui.Entry
import dev.goatty.mobile.ui.FinderPage
import dev.goatty.mobile.ui.GoattyTheme
import dev.goatty.mobile.ui.Locked
import dev.goatty.mobile.ui.NoticesPage
import dev.goatty.mobile.ui.Places
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.Toasts
import dev.goatty.mobile.ui.Window
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.FormActions
import dev.goatty.mobile.ui.hosts.HomePage
import dev.goatty.mobile.ui.hosts.HostActions
import dev.goatty.mobile.ui.hosts.HostForm
import dev.goatty.mobile.ui.hosts.HostPage
import dev.goatty.mobile.ui.hosts.HostsPage
import dev.goatty.mobile.ui.hosts.QuestionDialog
import dev.goatty.mobile.ui.keys.KeyPage
import dev.goatty.mobile.ui.keys.KeysPage
import dev.goatty.mobile.ui.settings.ColorBars
import dev.goatty.mobile.ui.settings.DesktopQuestion
import dev.goatty.mobile.ui.settings.RestoreQuestion
import dev.goatty.mobile.ui.settings.SettingsHub
import dev.goatty.mobile.ui.settings.SettingsList
import dev.goatty.mobile.ui.settings.SettingsPage
import dev.goatty.mobile.ui.settings.ThemesPage
import dev.goatty.mobile.ui.setup.Fitting
import dev.goatty.mobile.ui.setup.RecorderParts
import dev.goatty.mobile.ui.setup.ToolsNotice
import dev.goatty.mobile.ui.setup.SavedBar
import dev.goatty.mobile.ui.terminal.ComposerBox
import dev.goatty.mobile.ui.terminal.KeyBar
import dev.goatty.mobile.ui.terminal.LinkBar
import dev.goatty.mobile.ui.terminal.LinkContent
import dev.goatty.mobile.ui.terminal.PanesSheet
import dev.goatty.mobile.ui.terminal.PasteDialog
import dev.goatty.mobile.ui.terminal.Sheet
import dev.goatty.mobile.ui.terminal.SideTabs
import dev.goatty.mobile.ui.terminal.TabBar
import dev.goatty.mobile.ui.terminal.TabMenu
import dev.goatty.mobile.ui.terminal.TerminalMenu
import dev.goatty.mobile.ui.terminal.WorkspacePage
import java.nio.file.Files
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** Pictures of the screens, with the real core's themes and settings. */
@OptIn(ExperimentalRoborazziApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-420dpi", application = android.app.Application::class)
class ScreensTest {
    @get:Rule val compose = createComposeRule()
    private lateinit var app: App
    private val now = (System.currentTimeMillis() / 1000).toULong()
    private val none = StartView(emptyList(), emptyList(), emptyList())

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

    private val devbox = Host("a", "devbox", "devbox.example.org", 22u, "me", "k", null, false, null, 20uL, way = Way.GOATTYD)
    private val nas = Host("b", "", "192.168.1.20", 2222u, "admin", null, null, true, null, 10uL, way = Way.GOATTYD)

    private fun session(id: Int, title: String, process: String, cwd: String, attached: Int = 0, pane: ULong? = null) =
        SessionView(id.toULong(), title, cwd, process, 80u, 24u, attached.toUInt(), 0uL, pane)

    private val sessions = listOf(
        session(3, "claude: fix the tests", "claude", "/home/me/code/goatty", pane = 1uL),
        session(2, "nvim src/main.rs", "nvim", "/home/me/code/goatty-mobile", attached = 1),
        session(1, "htop", "htop", "/home/me"),
    )

    private fun view(host: Host, phase: Phase, sessions: List<SessionView> = emptyList(), update: Boolean = false, login: LoginWay? = LoginWay.KEY) =
        HostView(host, phase, "devbox", "linux", "0.4.6", update, 38u, login, sessions, 1uL, color = if (host.id == "a") 0xff88c0d0u else 0xffb48eadu).copy(icon = if (host.id == "a") "rocket" else "server")

    private fun pane(id: Int, title: String, link: PaneLink = PaneLink.Connected, state: ProgramState? = null, watching: Boolean = false) = PaneView(
        id.toULong(), "a", id.toULong(), title, "zsh", "/home/me/code", link, watching, 120u, 40u, "main",
        state?.let { ProgramReport("claude", it, null, null, null, null) }, true, true, false, ProgramIcon.Terminal, false,
    )

    private val claude = ProgramIcon.Agent(Agent.CLAUDE_CODE)

    private fun tab(id: Int, host: Host, title: String, icon: ProgramIcon = ProgramIcon.Terminal, state: ProgramState? = null, mark: Activity? = null, split: Boolean = false): TabView {
        val report = state?.let { ProgramReport("claude", it, null, null, null, if (it == ProgramState.WORKING) 40u else null) }
        fun spot(session: Int, title: String, area: Area) = PaneSpot(host.id, session.toULong(), null, title, "zsh", "/home/me/code/goatty", icon, report, mark, false, area, false, false, false, null)
        val panes = if (split) listOf(spot(id, title, Area(0f, 0f, 0.5f, 1f)), spot(id + 50, "htop", Area(0.5f, 0f, 0.5f, 0.6f)), spot(id + 60, "logs", Area(0.5f, 0.6f, 0.5f, 0.4f))) else listOf(spot(id, title, Area(0f, 0f, 1f, 1f)))
        return TabView(id.toULong(), host.id, null, panes, emptyList(), id.toULong(), false, report, mark)
    }

    private val workspace = WorkspaceView(
        "w", "goatty", listOf(WorkspaceHost("a", true, 3u), WorkspaceHost("b", true, 1u)),
        listOf(
            tab(1, devbox, "Fix the tests", claude, ProgramState.BLOCKED), tab(2, devbox, "zsh", split = true), tab(3, devbox, "nvim main.rs", mark = Activity.FINISHED),
            tab(4, nas, "htop", mark = Activity.BELL), tab(5, nas, "Write the docs", claude, ProgramState.WORKING),
        ),
        listOf(tab(9, devbox, "cargo watch")), 2uL, emptyList(), true,
    )

    private val start = StartView(
        listOf(
            WorkspaceCard("w", "goatty", listOf(CardHost("a", 3u, 20uL), CardHost("b", 1u, 20uL)), 4u, now - 120uL, workspace.tabs[1].panes.map { it.area }, false),
            WorkspaceCard("x", "homelab", listOf(CardHost("b", 1u, 20uL)), 1u, now - 90_000uL, listOf(Area(0f, 0f, 1f, 1f)), false),
        ),
        listOf(RunningCard("a", 7uL, null, "htop", "htop", "/home/me", ProgramIcon.Terminal, 0uL, null, null, 1u)),
        listOf(
            AgentCard("a", 1uL, "w", 1uL, claude, "Claude Code", "Fix the tests", "/home/me/code/goatty", ProgramReport("claude", ProgramState.BLOCKED, WaitsFor.PERMISSION, null, "cargo test", null)),
            AgentCard("b", 5uL, "w", 5uL, claude, "Claude Code", "Write the docs", "/home/me/code/docs", ProgramReport("claude", ProgramState.WORKING, null, null, "Reading", null)),
        ),
    )


    @Test fun welcome() = shoot("welcome") { HomePage(emptyList(), none) }

    @Test fun home() = shoot("home") {
        HomePage(
            listOf(view(devbox, Phase.Connected, sessions), view(nas, Phase.Idle)), start, "x", 2,
        )
    }

    @Test fun homeLight() = shoot("home-light", light = true) {
        HomePage(listOf(view(devbox, Phase.Connected, sessions), view(nas, Phase.Failed("No route to host", FailureKind.NETWORK))), none)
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
        QuestionDialog(Question(1uL, "a", "devbox", "me@devbox.example.org:22", QuestionKind.HostKey("ssh-ed25519", "SHA256:uNiVztksCsDhcc0u9e8BrGKvkZ1ptIXTYTa3P1ZXbKs", false))) { _, _, _ -> }
    }

    @Test fun login() = shoot("login") {
        QuestionDialog(Question(1uL, "a", "devbox", "me@devbox.example.org:22", QuestionKind.Login("", "", listOf(QuestionField("Password:", false)), true, false, true))) { _, _, _ -> }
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

    @Test fun settings() = shoot("settings") { SettingsHub() }

    @Test fun settingsLight() = shoot("settings-light", light = true) { SettingsHub() }

    private fun shoot(page: SettingsPage, light: Boolean = false) =
        shoot("settings-${page.name.lowercase()}" + if (light) "-light" else "", light) { SettingsList(page, app.settings(), app.themes()) }

    @Test fun settingsAppearance() = shoot(SettingsPage.APPEARANCE)

    @Test fun settingsAppearanceLight() = shoot(SettingsPage.APPEARANCE, light = true)

    @Test fun settingsKeyboard() = shoot(SettingsPage.KEYBOARD)

    @Test fun settingsKeyBar() = shoot(SettingsPage.KEY_BAR)

    @Test fun settingsTouch() = shoot(SettingsPage.TOUCH)

    @Test fun settingsTabs() = shoot(SettingsPage.TABS)

    @Test fun settingsNotifications() = shoot(SettingsPage.NOTIFICATIONS)

    @Test fun settingsData() = shoot(SettingsPage.DATA)

    @Test fun settingsSecurity() = shoot(SettingsPage.SECURITY)

    @Test fun settingsClipboard() = shoot(SettingsPage.CLIPBOARD)

    @Test fun settingsTroubleshooting() = shoot(SettingsPage.TROUBLESHOOTING)

    @Test fun savedBar() = shoot("saved-bar") {
        Column {
            SavedBar(Saving.Now, false)
            SavedBar(Saving.Done, true)
            SavedBar(Saving.Failed("The host didn't answer. Your change is still here."), true)
        }
    }

    /** Without their dialog: one with a text field never comes to rest under Robolectric, not even Material's own. */
    @Test fun recorder() = shoot("recorder") { Column(Modifier.padding(24.dp)) { RecorderParts({ app.checkShortcut("find", it) }, { true }, { null }, "ctrl-shift-t") {} } }

    @Test fun color() = shoot("color") { Column(Modifier.padding(24.dp), Arrangement.spacedBy(12.dp)) { ColorBars(0xff1e1e2eu) {} } }

    /** Half a color on the way to a whole one doesn't move the bars; a whole one does. */
    @Test fun writtenColorsMoveTheBarsWhenWhole() {
        val picked = mutableListOf<UInt?>()
        shoot("color-written") { Column(Modifier.padding(24.dp)) { ColorBars(0xff0c0c0fu) { picked += it } } }
        fun hue() = compose.onNodeWithContentDescription("Hue").fetchSemanticsNode().config[androidx.compose.ui.semantics.SemanticsProperties.ProgressBarRangeInfo].current
        val before = hue()
        for (text in listOf("#0c0c", "#0c0", "#0c0zzz")) {
            compose.onNode(hasSetTextAction()).performTextReplacement(text)
            assertEquals(text, before, hue(), 0.01f)
        }
        assertEquals("not a color", null, picked.last())
        compose.onNode(hasSetTextAction()).performTextReplacement("#00cc00")
        assertEquals(1 / 3f, hue(), 0.01f)
        assertEquals(0xff00cc00u, picked.last())
    }

    @Test fun restore() = shoot("restore") { RestoreQuestion(BackupContents(true, true, listOf("Unknown setting: wobbly")), "devbox") }

    @Test fun desktop() = shoot("desktop") { DesktopQuestion(DesktopSettings("Nord", 3u, 0u)) }

    @Test fun tools() = shoot("tools") {
        Column(Modifier.padding(16.dp), Arrangement.spacedBy(12.dp)) {
            val all = listOf("fzf", "fzf-tab", "Autosuggestions", "Starship")
            ToolsNotice(all, "devbox", null, null, {}) {}
            ToolsNotice(all, "devbox", Fitting("a", all, 1), null) {}
            ToolsNotice(all.take(1), "devbox", null, "Fzf: couldn't reach github.com.") {}
        }
    }

    @Test fun themes() = shoot("themes") { ThemesPage(app.settings(), app.themes()) }

    private val off = ModifierStates(ModifierState.OFF, ModifierState.OFF, ModifierState.OFF, ModifierState.OFF)

    /** The other hosts of a workspace, not connected and not saved here. */
    private fun tabsElsewhere(name: String, light: Boolean) = shoot(name, light) {
        val ws = workspace.copy(tabs = workspace.tabs.take(1), hosts = workspace.hosts.take(1), active = 1uL, elsewhere = listOf(Elsewhere("nas", "b"), Elsewhere("mini", null)))
        TabBar(ws, 1uL, listOf(view(devbox, Phase.Connected), view(nas, Phase.Idle)), app.settings(), emptyList(), Window(411.dp, 891.dp), true)
    }

    @Test fun tabsElsewhere() = tabsElsewhere("tabs-elsewhere", false)

    @Test fun tabsElsewhereLight() = tabsElsewhere("tabs-elsewhere-light", true)

    @Test fun terminalParts() = shoot("terminal-parts") {
        Column(Modifier.fillMaxWidth()) {
            val hosts = listOf(view(devbox, Phase.Connected), view(nas, Phase.Connected).copy(color = 0xffb48eadu))
            TabBar(workspace, 2uL, hosts, app.settings(), emptyList(), Window(411.dp, 891.dp), true)
            LinkBar(pane(1, "x", PaneLink.Reconnecting), view(devbox, Phase.Reconnecting("No answer for 20 s")))
            LinkBar(pane(1, "x", watching = true), view(devbox, Phase.Connected))
            LinkBar(pane(1, "x"), view(devbox, Phase.Connected), offline = true)
            LinkBar(pane(1, "x", PaneLink.NeedsUser), view(devbox, Phase.NeedsUser("")))
            LinkBar(pane(1, "x", PaneLink.Exited(1u)), view(devbox, Phase.Connected))
            LinkBar(pane(1, "x", PaneLink.Lost("This session is gone.")), view(devbox, Phase.Connected))
            ComposerBox(TextFieldState("Rename the function and\nrun the tests again"), false, true, "Message to claude")
            KeyBar(app.keyLayout(), app.programRow("nvim"), off.copy(ctrl = ModifierState.ONCE, alt = ModifierState.LOCKED), app.settings(), { _, _ -> }, { _, _, _ -> }, startOpen = true)
            KeyBar(app.keyLayout(), null, off, app.settings(), { _, _ -> }, { _, _, _ -> })
        }
    }

    @Test fun menu() = shoot("menu") { Column(Modifier.padding(top = 24.dp)) { TerminalMenu(pane(1, "zsh"), both[0], both, false, 12f, true) } }

    @Test fun menuWatching() = shoot("menu-watching", light = true) { Column(Modifier.padding(top = 24.dp)) { TerminalMenu(pane(1, "zsh", watching = true).copy(lineEditing = false), both[0], both, true, 12.5f, true) } }

    private val both get() = listOf(view(devbox, Phase.Connected, sessions), view(nas, Phase.Connected).copy(color = 0xffb48eadu))

    private val away get() = listOf(both[0], both[1].copy(phase = Phase.NeedsUser("")), view(nas.copy(id = "c", name = "mini"), Phase.Idle).copy(color = 0xffa3be8cu))

    @Test fun workspace() = shoot("workspace") { WorkspacePage(workspace, both, start.running) }

    @Test fun workspaceLight() = shoot("workspace-light", light = true) { WorkspacePage(workspace.copy(elsewhere = listOf(Elsewhere("studio", null))), away, start.running, pinned = true) }

    @Test fun workspaceFind() {
        shoot("workspace-find") { WorkspacePage(workspace, both, start.running, look = "docs") }
        compose.onNodeWithText("Write the docs").assertExists()
        compose.onNodeWithText("htop").assertDoesNotExist()
    }

    /** One host, one tab: nothing to look through. */
    @Test fun workspaceSmall() {
        shoot("workspace-small") { WorkspacePage(workspace.copy(hosts = workspace.hosts.take(1), tabs = workspace.tabs.take(1), detached = emptyList()), both, emptyList()) }
        compose.onNodeWithContentDescription("Find a tab").assertDoesNotExist()
    }

    /** What an agent needs leaves the names readable on a small phone with big text. */
    @Test @Config(qualifiers = "w320dp-h640dp-320dpi", fontScale = 1.3f) fun homeNarrow() = shoot("home-narrow") { HomePage(both, start) }

    @Test fun tabMenu() = shoot("tab-menu") { Column(Modifier.padding(top = 24.dp)) { TabMenu(workspace.tabs[1], "zsh", both[0], both, 1, 5, true, look = "$ cargo test\n8 passed") } }

    @Test fun panes() = shoot("panes") { Column(Modifier.padding(top = 24.dp)) { PanesSheet(workspace.tabs[1], true) } }

    @Test fun sideTabs() = shoot("side-tabs", light = true) { SideTabs(workspace, 2uL, both, app.settings(), emptyList()) }

    @Test fun finder() = shoot("finder") {
        FinderPage(listOf(Entry("Tab", "Fix the tests", "goatty"), Entry("Workspace", "homelab", "nas"), Entry("", "Split to the right"), Entry("Settings", "Text size", "Appearance")), "Search everything", start = "te")
    }

    @Test fun notices() = shoot("notices") {
        val n = Notice("a/1", NoticeKind.WAITING, "Claude Code needs permission", "cargo test --workspace", "a", 1uL, "w", 1uL, now - 60uL, true, false)
        Box {
            NoticesPage(listOf(n, n.copy(key = "b/5", kind = NoticeKind.DONE, title = "Claude Code is done", body = "The docs are written.", hostId = "b")), both)
            Toasts(listOf(n), both, Modifier.align(androidx.compose.ui.Alignment.BottomCenter))
        }
    }

    @Test fun locked() = shoot("locked") { Locked() }

    @Test fun paste() = shoot("paste") {
        PasteDialog(Sheet.Paste("curl -fsSL https://example.org/install.sh | \\\n  sh\u200b\n", listOf(PasteWarning.RunsCommands(1u), PasteWarning.DownloadToShell, PasteWarning.HiddenCharacters(1u))))
    }

    @Test fun link() = shoot("link") { Column { LinkContent(LinkTarget.Remote("/home/me/code/goatty/src/main.rs", 12u, null, false, 18_400uL, true)) } }
}
