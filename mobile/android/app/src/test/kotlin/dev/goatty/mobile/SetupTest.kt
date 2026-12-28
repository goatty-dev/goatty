package dev.goatty.mobile

import dev.goatty.mobile.ui.settings.settingEntries
import dev.goatty.mobile.ui.settings.SettingsPage
import dev.goatty.mobile.ui.find
import androidx.compose.ui.test.assertIsDisplayed
import android.app.Application
import android.os.Handler
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.compose.ui.test.hasClickAction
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
import dev.goatty.mobile.background.name
import dev.goatty.mobile.core.Core
import dev.goatty.mobile.core.Saving
import dev.goatty.mobile.core.SetupState
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Finder
import dev.goatty.mobile.ui.Root
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.front
import dev.goatty.mobile.ui.settings.ShellPage
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.android.asCoroutineDispatcher
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.ParameterizedRobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** The settings of a host's shells, plugins and snippets, with the host that lives inside the app. Pictures land in `build/screens/setup`. */
@OptIn(ExperimentalRoborazziApi::class)
@RunWith(ParameterizedRobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], application = Application::class)
class SetupTest(private val name: String, qualifiers: String, private val scale: Float) {
    init {
        // Before the rule starts the activity.
        RuntimeEnvironment.setQualifiers(qualifiers)
        RuntimeEnvironment.setFontScale(scale)
    }

    @get:Rule val compose = createAndroidComposeRule<ComponentActivity>()

    companion object {
        @JvmStatic
        @ParameterizedRobolectricTestRunner.Parameters(name = "{0}")
        fun sizes() = listOf<Array<Any>>(
            arrayOf("phone", "w411dp-h891dp-420dpi", 1f),
            arrayOf("small", "w320dp-h640dp-320dpi", 1.3f),
            arrayOf("tablet-land", "w1280dp-h800dp-land-320dpi", 1f),
        )
    }

    private lateinit var core: Core
    private lateinit var state: AppState
    private val term get() = state.terminal!!

    private fun until(what: String, done: () -> Boolean) = try {
        compose.waitUntil(what, 8_000) {
            shadowOf(Looper.getMainLooper()).idle()
            done()
        }
    } catch (e: Throwable) {
        shoot("99-failed")
        throw AssertionError("$what: said ${state.messages.currentSnackbarData?.visuals?.message}, at ${state.stack.toList()}, setup ${setup()?.run { "$state $saving" }}, text ${text()}", e)
    }

    private fun shoot(what: String) {
        compose.waitForIdle()
        captureScreenRoboImage("build/screens/setup/$name-$what.png")
    }

    private fun front() = core.workspace.value?.let { w -> w.tabs.find { it.id == w.active } }
    private fun text() = front()?.front?.pane?.let(core.app::pane)?.screenText()?.filter { it.isNotBlank() }
    private fun setup() = core.setups.value["demo"]
    private fun ui(what: () -> Unit) {
        compose.runOnUiThread(what)
        compose.waitForIdle()
    }

    private fun there(text: String) = compose.onAllNodesWithText(text, substring = true).fetchSemanticsNodes().isNotEmpty()

    private fun visit(what: String, screen: Screen, wait: String? = null) {
        ui { state.go(screen) }
        if (wait != null) until("$what shows $wait") { there(wait) }
        shoot(what)
    }

    private fun begin() {
        core = Core(compose.activity)
        state = AppState(core, CoroutineScope(SupervisorJob() + Handler(Looper.getMainLooper()).asCoroutineDispatcher()))
        compose.setContent { Root(state) }
        compose.onNodeWithText("Look around first").performScrollTo().performClick()
        until("the workspace") { front()?.panes?.size == 2 && text()?.any { "guest@demo" in it } == true }
        ui {
            state.setupHost = "demo"
            state.edit { core.app.loadSetup("demo") }
        }
        until("its setup") { setup()?.state == SetupState.Ready }
    }

    @After
    fun forget() {
        if (::core.isInitialized) runCatching { core.app.forgetHost("demo") }
    }

    @Test
    fun everyPage() {
        begin()
        ui { state.goTo(Screen.Settings) }
        shoot("01-settings")
        for ((i, p) in ShellPage.entries.withIndex()) visit("0${2 + i}-${p.name.lowercase()}", Screen.ShellOf(p))
        visit("05-prompt", Screen.Prompt)
        visit("06-prompt-parts", Screen.PromptParts)
        visit("07-folders", Screen.Folders)
        visit("08-health", Screen.Health, "zsh")
        visit("09-versions", Screen.Versions, "In use")
        visit("10-plugins", Screen.Plugins, "Autosuggestions")
        visit("11-plugin", Screen.Plugin("fzf"), "fzf")
        visit("12-plugin-git", Screen.Plugin("git-tools"))
        visit("13-install", Screen.InstallPlugin("docker"), "Install")
        visit("14-snippets", Screen.Snippets, "Weather for a city")
        visit("15-snippet", Screen.EditSnippet("", setup()!!.snippets.first { it.plugin.isEmpty() }.id))
        visit("16-snippet-new", Screen.EditSnippet("", "", "tar xzf photos.tar.gz -C ~/photos"))
        visit("17-aliases", Screen.Aliases)
        visit("18-alias-new", Screen.EditAlias(false, null))
        visit("19-found-aliases", Screen.FoundAliases, "Copy")
        visit("20-expansions", Screen.Expansions)
        visit("21-expansion-new", Screen.EditExpansion("", ""))
        visit("22-commands", Screen.Commands)
        visit("23-command-new", Screen.EditCommand(null))
        visit("24-shortcuts", Screen.Shortcuts, "Copy the selection")
        visit("25-shortcut", Screen.Shortcut("new_tab"))
        visit("26-backup", Screen.Backup)
        visit("27-theme", Screen.EditTheme(core.settings.value.theme))
        visit("28-themes", Screen.Themes)
        visit("29-key-bar", Screen.KeyBar)
        visit("37-agent-hooks", Screen.AgentHooks, "Claude Code")
    }

    /** A change is there at once, says when it's saved, and can be taken back. */
    @Test
    fun aChangeIsSavedAndTakenBack() {
        begin()
        ui { state.go(Screen.ShellOf(ShellPage.HISTORY)) }
        val before = setup()!!.config.historyNoSpace
        compose.onNodeWithText("Skip commands after a space").performScrollTo().performClick()
        until("the change") { setup()!!.config.historyNoSpace != before }
        until("saved") { setup()!!.saving == Saving.Done && there("New shells use it") }
        shoot("30-saved")
        compose.onNodeWithText("Undo").performClick()
        until("it's back") { setup()!!.config.historyNoSpace == before }
        until("saved again") { setup()!!.saving == Saving.Done }
        // It's over after a while, though no page of the host is open.
        ui { state.goTo(Screen.Home) }
        until("nothing left to say") { setup()!!.saving == Saving.Not }
    }

    /** What's found on the start screen happens in the terminal. */
    @Test
    fun aSnippetIsFoundFromHome() {
        begin()
        until("its snippets") { setup()!!.snippets.isNotEmpty() }
        ui { state.goTo(Screen.Home) }
        ui { state.finder = Finder.EVERYTHING }
        compose.onNode(hasSetTextAction()).performTextInput("weather")
        until("the snippet") { there("Weather for a city") }
        compose.onNodeWithText("Weather for a city", substring = true).performClick()
        until("its blanks") { state.top == Screen.Terminal && state.terminal?.picking != null && there("City") }
    }

    /** Saving too early says what's missing. */
    @Test
    fun anUnfinishedSnippetSaysWhy() {
        begin()
        ui { state.go(Screen.EditSnippet("", "")) }
        compose.onNodeWithText("Save").performClick()
        shoot("38-unfinished")
        val hint = compose.onNodeWithText("Type a command first").assertIsDisplayed().fetchSemanticsNode().boundsInRoot
        val save = compose.onNodeWithText("Save").fetchSemanticsNode().boundsInRoot
        assertEquals("the button isn't over it", true, hint.bottom <= save.top)
        assertEquals(Screen.EditSnippet("", ""), state.top)
    }

    @Test
    fun aPluginIsInstalled() {
        begin()
        ui { state.go(Screen.InstallPlugin("docker")) }
        until("the plan") { compose.onAllNodes(hasText("Install") and hasClickAction()).fetchSemanticsNodes().isNotEmpty() }
        compose.onNode(hasText("Install") and hasClickAction()).performClick()
        until("it's there") { setup()!!.plugins.any { it.id == "docker" } }
        shoot("31-installed")
    }

    /** Find it by a few letters, fill it in, and it stands at the prompt. */
    @Test
    fun aSnippetIsPutAtThePrompt() {
        begin()
        ui { term.onAction("snippets") }
        until("the list") { there("Weather for a city") }
        shoot("32-picker")
        compose.onNode(hasSetTextAction()).performTextInput("weath")
        shoot("33-picker-found")
        compose.onNodeWithText("Weather for a city").performClick()
        // The row in the list says "City" too, and its search would take what's typed.
        until("its blanks") { compose.onAllNodes(hasSetTextAction() and hasContentDescription("City")).fetchSemanticsNodes().isNotEmpty() }
        shoot("34-fill")
        compose.onNode(hasSetTextAction()).performTextInput("oslo")
        shoot("35-filled")
        compose.onNodeWithText("Insert").performClick()
        until("the line") { text()?.joinToString("").orEmpty().replace(Regex(" +"), " ").contains("cargo run -- oslo") }
        until("the panel is gone") { term.picking == null }
        shoot("36-placed")
    }

    /** A setting that's found is in sight, also one that's folded away. */
    @Test
    fun theSearchLeadsToTheSetting() {
        begin()
        until("its plugins") { setup()!!.plugins.isNotEmpty() }
        val all = settingEntries(state, setup())
        assertEquals("Font", find("font", all).first().name)
        assertEquals(true, find("ctrl", all).take(3).any { it.name == "Shortcuts" })
        for ((query, where) in listOf("floating pane height" to Screen.SettingsOf(SettingsPage.TABS), "previews" to Screen.Plugin("fzf"), "git branch" to Screen.PromptParts, "rust" to Screen.PromptParts)) {
            val hit = find(query, all).first()
            ui { hit.go() }
            assertEquals(where, state.top)
            until("${hit.name} is in sight") { runCatching { compose.onNodeWithText(hit.name).assertIsDisplayed() }.isSuccess }
            until("it's over") { state.aim.at == null }
        }
    }
}
