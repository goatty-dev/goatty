package dev.goatty.mobile

import android.view.View
import android.view.ViewGroup
import android.view.accessibility.AccessibilityManager
import androidx.activity.ComponentActivity
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithContentDescription
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import com.github.takahirom.roborazzi.ExperimentalRoborazziApi
import com.github.takahirom.roborazzi.captureScreenRoboImage
import dev.goatty.mobile.core.CellSize
import dev.goatty.mobile.core.Core
import dev.goatty.mobile.core.Host
import dev.goatty.mobile.core.KeyAction
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.QuestionKind
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.terminal.TerminalView
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Root
import dev.goatty.mobile.ui.Screen
import kotlinx.coroutines.MainScope
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** The whole app with a shell in the test host. Needs `testhost/run.sh up` and `GOATTY_TESTHOST=1`. */
@OptIn(ExperimentalRoborazziApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-420dpi", application = android.app.Application::class)
class AppTest {
    @get:Rule val compose = createAndroidComposeRule<ComponentActivity>()

    private fun until(what: String, done: () -> Boolean) = compose.waitUntil(what, 20_000, done)

    @Test
    fun aShellAndItsWayBack() {
        assumeTrue(System.getenv("GOATTY_TESTHOST") == "1")
        shadowOf(compose.activity.getSystemService(AccessibilityManager::class.java)).setEnabled(true)
        val core = Core(compose.activity)
        val state = AppState(core, MainScope())
        compose.setContent { Root(state) }
        val id = core.app.saveHost(Host("", "testhost", "127.0.0.1", 2200u, "dev", null, null, false, null, 0uL), null)
        core.app.connect(id)
        until("connected") {
            for (q in core.app.questions()) {
                core.app.answer(q.id, true, if (q.kind is QuestionKind.Login) listOf("goatty-test") else emptyList(), false)
            }
            core.app.hosts().first().phase == Phase.Connected
        }
        val pane = core.app.openPane(id, null, CellSize(50u, 30u, 1u, 1u), null)
        core.reread(Topic.PANES)
        until("the prompt") { core.panes.value.isNotEmpty() && pane.screenText().any { it.isNotBlank() } }
        compose.runOnUiThread { state.go(Screen.Terminal(pane.id())) }
        pane.compose("echo seen-by-everyone", true)
        until("the output") { "seen-by-everyone" in pane.screenText().map(String::trim) }
        compose.waitForIdle()

        // The bar with the tabs is there, and drawn over nothing and by nothing.
        compose.onNodeWithContentDescription("Terminal menu").assertIsDisplayed()
        captureScreenRoboImage("build/screens/app.png")

        // A screen reader gets the lines.
        val view = find(compose.activity.window.decorView) ?: error("no terminal")
        val lines = compose.runOnUiThread {
            val all = view.accessibilityNodeProvider
            all.createAccessibilityNodeInfo(View.NO_ID)!!
            pane.screenText().indices.mapNotNull(all::createAccessibilityNodeInfo)
        }
        assertTrue(lines.any { it.text.trim() == "seen-by-everyone" })
        assertTrue(lines.all { it.isVisibleToUser && it.isImportantForAccessibility })

        // A coding agent that says what it is gets the composer, if that's wanted.
        // (goatty forgets it when the program ends.)
        val agent = { name: String -> pane.compose("printf '\\033]7501;state=working:app=$name\\007'; sleep 60", true) }
        agent("claude")
        until("the agent") { core.panes.value.first().report?.app == "claude" }
        compose.waitForIdle()
        compose.onNodeWithContentDescription("Message to claude").assertDoesNotExist()
        compose.runOnUiThread { core.change { it.copy(composerForAgents = true) } }
        pane.bar(KeyAction.Key("ctrl-c"), false)
        until("its end") { core.panes.value.first().report == null }
        agent("codex")
        until("the other agent") { core.panes.value.first().report?.app == "codex" }
        compose.waitUntil("the composer", 20_000) { compose.onAllNodesWithContentDescription("Message to codex").fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithContentDescription("Close the composer").performClick()

        compose.onNodeWithContentDescription("Back").performClick()
        compose.waitForIdle()
        assertEquals(Screen.Computers, state.top)
        compose.onNodeWithText("Open here").assertIsDisplayed()
        core.app.closePane(pane.id(), true)
        core.app.disconnect(id)
    }

    private fun find(v: View): TerminalView? = when (v) {
        is TerminalView -> v
        is ViewGroup -> (0 until v.childCount).firstNotNullOfOrNull { find(v.getChildAt(it)) }
        else -> null
    }
}
