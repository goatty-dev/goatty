package dev.goatty.mobile.ui.terminal

import dev.goatty.mobile.core.Area
import dev.goatty.mobile.core.PaneSpot
import dev.goatty.mobile.core.ProgramIcon
import dev.goatty.mobile.core.TabView
import org.junit.Assert.assertEquals
import org.junit.Test

class TabNamesTest {
    private fun pane(title: String, cwd: String?, name: String? = null) = TabView(
        0uL, "a", name, listOf(PaneSpot("a", 1uL, 1uL, title, "zsh", cwd, ProgramIcon.Terminal, null, null, false, Area(0f, 0f, 1f, 1f), false, false, false, null)),
        emptyList(), 1uL, false, null, null,
    )

    @Test
    fun onlySameTitlesGetMore() {
        assertEquals(listOf("vim", "zsh"), tabNames(listOf(pane("vim", "/a"), pane("zsh", "/a"))))
        assertEquals(listOf("zsh code", "zsh etc", "vim"), tabNames(listOf(pane("zsh", "/home/me/code"), pane("zsh", "/etc/"), pane("vim", "/"))))
        assertEquals(listOf("zsh code 1", "zsh code 2", "zsh /"), tabNames(listOf(pane("zsh", "/home/me/code"), pane("", "/srv/code"), pane("zsh", "/"))))
        assertEquals(listOf("zsh 1", "zsh 2"), tabNames(listOf(pane("zsh", null), pane("zsh", null))))
    }
}
