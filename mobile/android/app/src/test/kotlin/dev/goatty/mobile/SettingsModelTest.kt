package dev.goatty.mobile

import dev.goatty.mobile.core.App
import dev.goatty.mobile.core.AppConfig
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.settings.Amount
import dev.goatty.mobile.ui.settings.Link
import dev.goatty.mobile.ui.settings.Pick
import dev.goatty.mobile.ui.settings.SHELVES
import dev.goatty.mobile.ui.settings.SettingsPage
import dev.goatty.mobile.ui.settings.Toggle
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.nio.file.Files

/** The list all settings pages are drawn from. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = android.app.Application::class)
class SettingsModelTest {
    private val start = App(AppConfig(Files.createTempDirectory("core").toString(), "Test phone"), QuietPlatform).settings()
    private val all = SettingsPage.entries.flatMap { p -> p.sections.flatMap { it.settings } }

    private fun Settings.fields() = Settings::class.java.declaredFields.filter { !java.lang.reflect.Modifier.isStatic(it.modifiers) }
        .associate { it.isAccessible = true; it.name to it.get(this) }

    private fun changed(to: Settings): Set<String> {
        val old = start.fields()
        return to.fields().filter { (k, v) -> old[k] != v }.keys
    }

    private fun <T> Pick<T>.others() = choices.map { it.value }.also { assertTrue(title, get(start) in it) }.filter { it != get(start) }.map { start.set(it) to it }
        .onEach { (s, v) -> assertEquals(title, v, get(s)) }.map { it.first }

    @Test
    fun everySettingIsSomewhereAndChangesOnlyItself() {
        val reached = mutableListOf<String>()
        for (x in all) {
            val after = when (x) {
                is Toggle -> listOf(x.set(start, !x.get(start)).also { assertEquals(x.title, !x.get(start), x.get(it)) })
                is Pick<*> -> x.others()
                is Amount -> listOf(x.set(start, if (x.get(start) == x.range.start) x.range.endInclusive else x.range.start))
                else -> continue
            }
            val names = after.map(::changed).toSet()
            assertEquals(x.title, 1, names.size)
            assertEquals(x.title, 1, names.first().size)
            reached += names.first()
        }
        // These have pages of their own, or are changed where they are.
        val pages = all.filterIsInstance<Link>().map { it.to }
        assertTrue(Screen.Themes in pages && Screen.Fonts in pages)
        val own = listOf("theme", "followSystem", "themeLight", "themeDark", "font", "fontFallbacks", "sidebarWidth", "sidebarCollapsed", "pinned")
        assertEquals(start.fields().keys.sorted(), (reached + own).sorted())
    }

    @Test
    fun everyPageIsReachableOnce() = assertEquals(SettingsPage.entries.sorted(), SHELVES.flatMap { it.pages }.sorted())

    @Test
    fun textsAreShort() {
        for (x in all) assertTrue(x.title, x.title.length <= 34)
        for (d in all.filterIsInstance<Toggle>().mapNotNull { it.detail } + SettingsPage.entries.map { it.summary }) assertTrue(d, d.length <= 40)
    }
}
