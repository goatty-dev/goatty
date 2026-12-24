package dev.goatty.mobile

import dev.goatty.mobile.core.App
import dev.goatty.mobile.core.AppConfig
import dev.goatty.mobile.core.HostConfig
import dev.goatty.mobile.core.StartupFiles
import dev.goatty.mobile.core.workspaceAction
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.settings.Amount
import dev.goatty.mobile.ui.settings.Link
import dev.goatty.mobile.ui.settings.Pick
import dev.goatty.mobile.ui.settings.SHELVES
import dev.goatty.mobile.ui.settings.Setting
import dev.goatty.mobile.ui.settings.SettingsPage
import dev.goatty.mobile.ui.settings.ShellPage
import dev.goatty.mobile.ui.settings.Texts
import dev.goatty.mobile.ui.settings.Toggle
import dev.goatty.mobile.ui.settings.Words
import java.io.File
import java.nio.file.Files
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** The list all settings pages are drawn from. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = android.app.Application::class)
class SettingsModelTest {
    private val app = App(AppConfig(Files.createTempDirectory("core").toString(), "Test phone"), QuietPlatform)
    private val start = app.settings()
    private val all = SettingsPage.entries.flatMap { p -> p.sections.flatMap { it.settings } }
    private val shell = ShellPage.entries.flatMap { p -> p.sections(false).flatMap { it.settings } }

    private fun fields(of: Any) = of.javaClass.declaredFields.filter { !java.lang.reflect.Modifier.isStatic(it.modifiers) }
        .associate { it.isAccessible = true; it.name to it.get(of) }

    private fun <S, T> Pick<S, T>.others(start: S) = choices.map { it.value }.filter { it != get(start) }.map { start.set(it) to it }
        .onEach { (s, v) -> assertEquals(title, v, get(s)) }.map { it.first }

    /** What [all] change, each of them one field. */
    private fun <S : Any> reached(all: List<Setting<S>>, start: S): List<String> = all.mapNotNull { x ->
        val after = when (x) {
            is Toggle<S> -> listOf(x.set(start, !x.get(start)).also { assertEquals(x.title, !x.get(start), x.get(it)) })
            is Pick<S, *> -> x.others(start)
            is Amount<S> -> listOf(x.set(start, if (x.get(start) == x.range.start) x.range.endInclusive else x.range.start))
            is Words<S> -> listOf(x.set(start, "a").also { assertEquals(x.title, "a", x.get(it)) })
            is Texts<S> -> listOf(x.set(start, listOf("a")).also { assertEquals(x.title, listOf("a"), x.get(it)) })
            else -> return@mapNotNull null
        }
        val old = fields(start)
        val names = after.map { a -> fields(a).filter { (k, v) -> old[k] != v }.keys }.toSet()
        assertEquals(x.title, 1, names.size)
        assertEquals(x.title, 1, names.first().size)
        names.first().first()
    }

    @Test
    fun everySettingIsSomewhereAndChangesOnlyItself() {
        val pages = all.filterIsInstance<Link<*>>().map { it.to }
        assertTrue(listOf(Screen.Themes, Screen.Fonts, Screen.Shortcuts, Screen.Health, Screen.Versions).all { it in pages })
        // These have pages of their own, or are changed where they are.
        val own = listOf("theme", "followSystem", "themeLight", "themeDark", "font", "fontFallbacks", "sidebarWidth", "sidebarCollapsed", "pinned")
        assertEquals(fields(start).keys.sorted(), (reached(all, start) + own).sorted())
    }

    @Test
    fun everyShellSettingIsSomewhereAndChangesOnlyItself() {
        val start = HostConfig(
            true, null, null, true, true, true, true, false, emptyList(), true, StartupFiles.AUTO, emptyList(), 50_000u, true, true, false, true, true, true, true, emptyList(), true, 5u,
        )
        // One of them is on a page more than once, for the other system.
        val got = ShellPage.entries.flatMap { p -> p.sections(true).flatMap { it.settings } }.let { reached(it, start) } + reached(shell, start)
        // On the pages of folders and of expansions.
        assertEquals(setOf("path", "expansions", "expansionHint"), fields(start).keys - got.toSet())
    }

    @Test
    fun everyPageIsReachableOnce() {
        val to = SHELVES.flatMap { s -> s.places.map { it.to } }
        assertEquals(to.distinct(), to)
        for (p in SettingsPage.entries) assertTrue(p.name, Screen.SettingsOf(p) in to || (p == SettingsPage.KEY_BAR && Screen.KeyBar in to))
        for (p in ShellPage.entries) assertTrue(p.name, Screen.ShellOf(p) in to)
        assertTrue(listOf(Screen.Prompt, Screen.Plugins, Screen.Snippets, Screen.Aliases, Screen.Expansions, Screen.Commands, Screen.Keys, Screen.Backup, Screen.About).all { it in to })
    }

    @Test
    fun textsAreShort() {
        for (x in all + shell) assertTrue(x.title, x.title.length <= 34)
        for (d in (all + shell).filterIsInstance<Toggle<*>>().mapNotNull { it.detail } + SHELVES.flatMap { it.places }.map { it.summary }) assertTrue(d, d.length <= 40)
    }

    /** What goatty has a shortcut for on a computer works with a keyboard here too. */
    @Test
    fun everyShortcutDoesSomething() {
        val sources = listOf("terminal/TerminalState.kt", "AppState.kt").joinToString("") { File("src/main/kotlin/dev/goatty/mobile/ui/$it").readText() }
        val lost = app.shortcuts(null).flatMap { it.rows }.map { it.action }.filter { "\"$it\"" !in sources && workspaceAction(it) == null }
        assertEquals(emptyList<String>(), lost)
    }
}
