package dev.goatty.mobile

import android.app.Application
import android.os.Handler
import android.os.Looper
import android.text.InputType
import android.view.inputmethod.EditorInfo
import androidx.activity.ComponentActivity
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import dev.goatty.mobile.core.ConfirmPaste
import dev.goatty.mobile.core.Core
import dev.goatty.mobile.core.InputMode
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Root
import dev.goatty.mobile.ui.front
import dev.goatty.mobile.ui.terminal.Sheet
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.android.asCoroutineDispatcher
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** What the keyboard app is told, and what comes from its clipboard. With the host inside the app. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-420dpi", application = Application::class)
class KeyboardTest {
    @get:Rule val compose = createAndroidComposeRule<ComponentActivity>()
    private lateinit var core: Core
    private lateinit var state: AppState
    private val term get() = state.terminal!!

    private fun text() = core.workspace.value?.let { w -> w.tabs.find { it.id == w.active } }?.front?.pane?.let(core.app::pane)?.screenText().orEmpty()

    private fun until(what: String, done: () -> Boolean) = try {
        compose.waitUntil(what, 20_000) {
            shadowOf(Looper.getMainLooper()).idle()
            done()
        }
    } catch (e: Throwable) {
        val view = state.terminal?.view
        throw AssertionError("$what: view ${view != null}, session ${view?.source != null}, sheet ${state.terminal?.sheet}, text ${text().filter { it.isNotBlank() }}", e)
    }

    private fun <T> ui(what: () -> T): T = compose.runOnUiThread<T>(what).also { compose.waitForIdle() }

    private fun described() = EditorInfo().also { info -> ui { term.view!!.onCreateInputConnection(info) } }

    private fun learns() = described().imeOptions and EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING == 0

    private fun commit(vararg texts: String) = ui {
        val keyboard = term.view!!.onCreateInputConnection(EditorInfo())
        for (t in texts) keyboard.commitText(t, 1)
    }

    @Before
    fun begin() {
        core = Core(compose.activity)
        state = AppState(core, CoroutineScope(SupervisorJob() + Handler(Looper.getMainLooper()).asCoroutineDispatcher()))
        compose.setContent { Root(state) }
        ui { state.lookAround() }
        // Without its session the view is there already, but what's typed goes nowhere.
        until("the prompt") { text().any { "guest@demo" in it } && state.terminal?.view?.source != null }
    }

    @After
    fun forget() {
        if (::core.isInitialized) runCatching { core.app.forgetHost("demo") }
    }

    @Test
    fun incognitoOnlyWhenAsked() {
        for (mode in listOf(InputMode.DIRECT, InputMode.COMPOSING)) {
            core.change { it.copy(inputMode = mode, incognitoKeyboard = false) }
            until("$mode learns") { learns() }
            core.change { it.copy(incognitoKeyboard = true) }
            until("$mode is incognito") { !learns() }
        }
        core.change { it.copy(inputMode = InputMode.DIRECT) }
        until("no suggestions") { described().inputType and InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS != 0 }
    }

    @Test
    fun aClipOfSeveralLinesIsAPaste() {
        core.change { it.copy(confirmPaste = ConfirmPaste.MULTILINE) }
        until("the setting") { core.settings.value.confirmPaste == ConfirmPaste.MULTILINE }
        commit("echo", " typed")
        until("typed text") { text().any { it.trimEnd().endsWith("$ echo typed") } }
        assertNull(term.sheet)

        commit("\necho one\necho two\n")
        until("the question") { term.sheet is Sheet.Paste }
        assertEquals("\necho one\necho two\n", (term.sheet as Sheet.Paste).text)
        assertTrue("nothing ran yet", text().none { it.trim() == "typed" || it.trim() == "one" })
        ui { term.sheet = null }

        // Enter by itself stays a key.
        commit("\n")
        until("the command ran") { text().any { it.trim() == "typed" } }
        assertNull(term.sheet)
    }
}
