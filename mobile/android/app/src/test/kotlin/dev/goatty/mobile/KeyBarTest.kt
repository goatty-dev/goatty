package dev.goatty.mobile

import android.view.View
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.rememberScrollableState
import androidx.compose.foundation.gestures.scrollable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.verticalScroll
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipeDown
import androidx.compose.ui.unit.dp
import dev.goatty.mobile.core.App
import dev.goatty.mobile.core.AppConfig
import dev.goatty.mobile.core.BarKey
import dev.goatty.mobile.core.KeyAction
import dev.goatty.mobile.core.KeyLayout
import dev.goatty.mobile.core.KeyRow
import dev.goatty.mobile.core.Modifier as ModifierKey
import dev.goatty.mobile.core.ModifierState
import dev.goatty.mobile.core.ModifierStates
import dev.goatty.mobile.ui.GoattyTheme
import dev.goatty.mobile.ui.terminal.KeepScrolling
import dev.goatty.mobile.ui.terminal.KeyBar
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import java.nio.file.Files

/** Fingers on the key bar and in the sheets over the terminal. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-420dpi", application = android.app.Application::class)
class KeyBarTest {
    @get:Rule val compose = createComposeRule()
    private lateinit var app: App
    private lateinit var view: View
    private val sent = mutableListOf<String>()

    @Before
    fun start() {
        app = App(AppConfig(Files.createTempDirectory("core").toString(), "Test phone"), QuietPlatform)
    }

    /** More keys than fit, so the row scrolls. */
    private fun bar() {
        val keys = listOf(BarKey("Ctrl", KeyAction.Modifier(ModifierKey.CTRL), emptyList())) + (1..12).map { BarKey("F$it", KeyAction.Key("f$it"), emptyList()) }
        val off = ModifierStates(ModifierState.OFF, ModifierState.OFF, ModifierState.OFF, ModifierState.OFF)
        val colors = app.colors()
        compose.setContent {
            view = LocalView.current
            GoattyTheme(colors) {
                KeyBar(
                    KeyLayout(listOf(KeyRow(keys)), emptyList(), emptyList()), null, off, app.settings().copy(haptics = true),
                    { a, _ -> sent += (a as KeyAction.Key).key }, { m, down, dropped -> sent += "$m ${if (down) "down" else if (dropped) "dropped" else "up"}" },
                )
            }
        }
        compose.waitForIdle()
    }

    private val buzz get() = shadowOf(view).lastHapticFeedbackPerformed()

    @Test
    fun scrollingTheRowIsSilent() {
        bar()
        for (from in listOf("f4", "Ctrl")) {
            compose.onNodeWithContentDescription(from).performTouchInput {
                down(center)
                repeat(12) { moveBy(androidx.compose.ui.geometry.Offset(-12.dp.toPx(), 0f), 12) }
                up()
            }
            compose.waitForIdle()
            assertEquals(emptyList<String>(), sent)
            assertEquals(-1, buzz)
        }
    }

    @Test
    fun aTapBuzzesWithItsKey() {
        bar()
        compose.onNodeWithContentDescription("f2").performTouchInput {
            down(center)
            advanceEventTime(40)
            up()
        }
        compose.waitForIdle()
        assertEquals(listOf("f2"), sent)
        assertNotEquals(-1, buzz)
    }

    @Test
    fun aSlowPressStillFires() {
        bar()
        compose.onNodeWithContentDescription("f3").performTouchInput {
            down(center)
            advanceEventTime(200)
            up()
        }
        compose.onNodeWithContentDescription("Ctrl").performTouchInput {
            down(center)
            advanceEventTime(200)
            up()
        }
        compose.waitForIdle()
        assertEquals(listOf("f3", "CTRL down", "CTRL up"), sent)
    }

    @Test
    fun aHeldKeyRepeats() {
        bar()
        compose.onNodeWithContentDescription("f3").performTouchInput {
            down(center)
            advanceEventTime(1500)
            up()
        }
        compose.waitForIdle()
        assertTrue(sent.toString(), sent.size > 3 && sent.all { it == "f3" })
    }

    /** What a sheet's list doesn't use of a pull must not reach the sheet: that made it flicker. */
    @Test
    fun aListKeepsItsScrolling() {
        var leaked = 0f
        compose.setContent {
            val scroll = rememberScrollState()
            Box(Modifier.scrollable(rememberScrollableState { leaked += it; it }, Orientation.Vertical)) {
                Column(Modifier.testTag("list").heightIn(max = 200.dp).fillMaxWidth().nestedScroll(KeepScrolling { scroll.maxValue > 0 }).verticalScroll(scroll)) {
                    repeat(20) { Box(Modifier.fillMaxWidth().height(60.dp)) }
                }
            }
        }
        compose.onNodeWithTag("list").performTouchInput { swipeDown() }
        compose.waitForIdle()
        assertEquals(0f, leaked)
    }
}
