package dev.goatty.mobile

import android.app.Application
import android.app.KeyguardManager
import android.os.Handler
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextInput
import com.github.takahirom.roborazzi.ExperimentalRoborazziApi
import com.github.takahirom.roborazzi.captureScreenRoboImage
import dev.goatty.mobile.core.AppLock
import dev.goatty.mobile.core.Core
import dev.goatty.mobile.core.Pane
import dev.goatty.mobile.core.Side
import dev.goatty.mobile.core.WorkspaceAction
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Asking
import dev.goatty.mobile.ui.Finder
import dev.goatty.mobile.ui.Root
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.label
import dev.goatty.mobile.ui.front
import dev.goatty.mobile.ui.settings.SettingsPage
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.android.asCoroutineDispatcher
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.ParameterizedRobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** The whole app with the host that lives inside it, on five screens. Pictures of every step land in `build/screens`. */
@OptIn(ExperimentalRoborazziApi::class)
@RunWith(ParameterizedRobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], application = Application::class)
class DemoTest(private val name: String, qualifiers: String) {
    init {
        // Before the rule starts the activity.
        RuntimeEnvironment.setQualifiers(qualifiers)
    }

    @get:Rule val compose = createAndroidComposeRule<ComponentActivity>()

    companion object {
        @JvmStatic
        @ParameterizedRobolectricTestRunner.Parameters(name = "{0}")
        fun sizes() = listOf(
            arrayOf("phone", "w411dp-h891dp-420dpi"),
            arrayOf("phone-land", "w891dp-h411dp-land-420dpi"),
            arrayOf("fold", "w673dp-h841dp-420dpi"),
            arrayOf("tablet", "w800dp-h1280dp-320dpi"),
            arrayOf("tablet-land", "w1280dp-h800dp-land-320dpi"),
        )
    }

    private lateinit var core: Core
    private lateinit var state: AppState

    private fun until(what: String, done: () -> Boolean) = try {
        compose.waitUntil(what, 20_000) {
            // Nobody else runs what was posted to the main thread.
            shadowOf(Looper.getMainLooper()).idle()
            done()
        }
    } catch (e: Throwable) {
        throw AssertionError("$what: said ${state.messages.currentSnackbarData?.visuals?.message}, at ${state.stack.toList()}, opening ${core.app.opening()}, showing ${core.workspace.value}, text ${pane()?.screenText()?.filter { it.isNotBlank() }}", e)
    }

    private fun shoot(what: String) {
        compose.waitForIdle()
        captureScreenRoboImage("build/screens/size/$name-$what.png")
    }

    private fun front() = core.workspace.value?.let { w -> w.tabs.find { it.id == w.active } }
    private fun pane(): Pane? = front()?.front?.pane?.let(core.app::pane)
    private fun act(action: WorkspaceAction) = compose.runOnUiThread { state.act(action) }

    @After
    fun forget() {
        // The demo goes on as long as the process does.
        if (::core.isInitialized) runCatching { core.app.forgetHost("demo") }
    }

    @Test
    fun everyScreen() {
        core = Core(compose.activity)
        // A dispatcher of this run: `Dispatchers.Main` keeps the first one's looper.
        state = AppState(core, CoroutineScope(SupervisorJob() + Handler(Looper.getMainLooper()).asCoroutineDispatcher()))
        compose.setContent { Root(state) }
        shoot("01-welcome")
        compose.onNodeWithText("Look around first").performScrollTo().performClick()
        until("the workspace") { front()?.panes?.size == 2 && pane()?.screenText()?.any { "This is a demo" in it } == true }
        assertEquals(Screen.Terminal, state.top)
        Thread.sleep(400)
        shoot("02-terminal")

        compose.onNodeWithContentDescription("Terminal menu").performClick()
        until("the menu") { compose.onAllNodesWithText("Find").fetchSemanticsNodes().isNotEmpty() }
        shoot("03-menu")
        compose.runOnUiThread { state.terminal!!.sheet = null }
        compose.runOnUiThread { state.terminal!!.onAction("list_sessions") }
        shoot("04-tabs")
        assertEquals(Screen.Workspace, state.top)
        // The one in front is a tap away, and so is the way back.
        compose.onNodeWithText(front()!!.label, substring = true).performClick()
        until("the terminal again") { state.top == Screen.Terminal && state.stack.count { it == Screen.Terminal } == 1 }
        compose.waitForIdle()

        act(WorkspaceAction.Split(Side.DOWN))
        until("another pane") { front()?.panes?.size == 3 && front()!!.panes.all { it.pane != null } }
        act(WorkspaceAction.NewFloating)
        until("a floating one") { front()?.panes?.any { it.floating } == true && front()!!.panes.all { it.pane != null } }
        Thread.sleep(400)
        shoot("05-panes")
        act(WorkspaceAction.ClosePane)
        until("it's gone") { front()?.panes?.size == 3 }

        // An agent asks for something in the other tab, and the start screen says so.
        until("the agent") { core.app.startView().agents.isNotEmpty() }
        compose.runOnUiThread { state.goTo(Screen.Home) }
        until("the start screen") { compose.onAllNodesWithText("Weather").fetchSemanticsNodes().isNotEmpty() }
        shoot("06-home")
        compose.runOnUiThread { state.finder = Finder.EVERYTHING }
        compose.waitForIdle()
        compose.onNode(hasSetTextAction() and hasContentDescription("Search everything")).performTextInput("text size")
        compose.waitForIdle()
        assertTrue(compose.onAllNodesWithText("Appearance").fetchSemanticsNodes().isNotEmpty())
        shoot("07-finder")
        compose.runOnUiThread { state.finder = null }
        compose.runOnUiThread { state.asking = Asking.Close(core.workspace.value!!.uid, "Weather") }
        shoot("08-dialog")
        compose.runOnUiThread { state.asking = null }

        compose.runOnUiThread { state.goTo(Screen.Hosts) }
        shoot("09-hosts")
        compose.runOnUiThread { state.go(Screen.Host("demo")) }
        shoot("10-host")
        compose.runOnUiThread { state.go(Screen.EditHost(null)) }
        shoot("11-form")
        compose.runOnUiThread { state.goTo(Screen.Settings) }
        shoot("12-settings")
        for ((i, page) in listOf(SettingsPage.APPEARANCE, SettingsPage.TABS, SettingsPage.NOTIFICATIONS, SettingsPage.SECURITY).withIndex()) {
            compose.runOnUiThread { state.go(Screen.SettingsOf(page)) }
            shoot("${13 + i}-${page.name.lowercase()}")
        }
        compose.runOnUiThread { state.go(Screen.Themes) }
        shoot("17-themes")
        compose.runOnUiThread { state.goTo(Screen.Settings) }
        compose.runOnUiThread { state.go(Screen.KeyBar) }
        shoot("18-key-bar")
        compose.runOnUiThread { state.goTo(Screen.Home) }
        compose.runOnUiThread { state.go(Screen.Notices) }
        shoot("19-notices")

        // Locked, nothing of it is there.
        shadowOf(compose.activity.getSystemService(KeyguardManager::class.java)).setIsDeviceSecure(true)
        compose.runOnUiThread {
            // As if the phone's own prompt was up.
            state.lock.asking = true
            core.change { it.copy(appLock = AppLock.ON_OPEN) }
            state.lock.left()
            state.lock.returned(AppLock.ON_OPEN)
        }
        compose.waitForIdle()
        assertTrue(state.lock.locked)
        compose.onNodeWithText("Notifications").assertDoesNotExist()
        shoot("20-locked")
        compose.runOnUiThread { state.lock.open() }

        // Back into it, and out of it for good.
        compose.runOnUiThread { state.goTo(Screen.Home) }
        compose.onNodeWithText("Weather").performClick()
        until("all its tabs") { state.top == Screen.Workspace }
        compose.waitForIdle()
        shoot("21-workspace")
        compose.onNodeWithText(front()!!.label, substring = true).performClick()
        until("the terminal") { state.top == Screen.Terminal }
        compose.runOnUiThread { state.run({ core.app.forgetHost("demo") }) }
        until("no workspace") { core.workspace.value == null && state.top == Screen.Home }
        assertNull(core.app.opening())
    }
}
