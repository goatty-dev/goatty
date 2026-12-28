package dev.goatty.mobile.terminal

import org.junit.Assert.assertEquals
import org.junit.Test

class RowAccessTest {
    @Test
    fun scrollingIsNotNews() {
        val before = listOf("$ ls", "a", "b", "")
        assertEquals(listOf("c", "$ "), RowAccess.newLines(before, listOf("a", "b", "c", "$ ")))
        assertEquals(emptyList<String>(), RowAccess.newLines(before, before))
        assertEquals("a second equal line is", listOf("a"), RowAccess.newLines(before, listOf("$ ls", "a", "a", "b")))
    }
}
