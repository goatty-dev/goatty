package dev.goatty.mobile.ui.terminal

import dev.goatty.mobile.core.PaneLink
import dev.goatty.mobile.core.PaneView
import org.junit.Assert.assertEquals
import org.junit.Test

class TabNamesTest {
    private fun pane(title: String, cwd: String?) =
        PaneView(0uL, "a", 0uL, title, "zsh", cwd, PaneLink.Connected, false, 80u, 24u, null, null, true, true, false)

    @Test
    fun onlySameTitlesGetMore() {
        assertEquals(listOf("vim", "zsh"), tabNames(listOf(pane("vim", "/a"), pane("zsh", "/a"))))
        assertEquals(listOf("zsh code", "zsh etc", "vim"), tabNames(listOf(pane("zsh", "/home/me/code"), pane("zsh", "/etc/"), pane("vim", "/"))))
        assertEquals(listOf("zsh code 1", "zsh code 2", "zsh /"), tabNames(listOf(pane("zsh", "/home/me/code"), pane("", "/srv/code"), pane("zsh", "/"))))
        assertEquals(listOf("zsh 1", "zsh 2"), tabNames(listOf(pane("zsh", null), pane("zsh", null))))
    }
}
