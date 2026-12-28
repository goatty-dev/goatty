package dev.goatty.mobile.terminal

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test

/** Edits as keyboards make them, and what a shell's line looks like after. */
class ImeShadowTest {
    private val line = StringBuilder()
    private val log = mutableListOf<String>()
    private var moved = 0

    private val shadow = ImeShadow(
        send = { delete, text ->
            log += if (delete > 0) "-$delete$text" else text
            repeat(delete) {
                if (line.isNotEmpty()) line.delete(line.offsetByCodePoints(line.length, -1), line.length)
            }
            line.append(text)
        },
        move = { moved += it },
    )

    private fun edit(f: ImeShadow.() -> Unit) {
        shadow.f()
        shadow.flush()
    }

    @Test
    fun plainTyping() {
        for (c in "ls -l") edit { commit(c.toString()) }
        assertEquals("ls -l", line.toString())
        assertEquals(5, log.size)
        edit { commit("\n") }
        assertEquals("", shadow.all())
    }

    @Test
    fun aComposedWordIsSentLetterByLetter() {
        for (w in listOf("g", "gi", "git")) edit { compose(w) }
        edit { commit("git ") }
        assertEquals("git ", line.toString())
        assertEquals(listOf("g", "i", "t", " "), log)
    }

    @Test
    fun autocorrectReplacesTheWord() {
        for (w in listOf("t", "te", "teh")) edit { compose(w) }
        edit { commit("the ") }
        assertEquals("the ", line.toString())
        assertEquals("-2he ", log.last())
    }

    @Test
    fun backspaceInsideAWord() {
        edit { compose("makr") }
        edit { compose("mak") }
        edit { compose("make") }
        assertEquals("make", line.toString())
    }

    @Test
    fun backspaceOnAnEmptyFieldStillReachesTheShell() {
        line.append("from history")
        edit { delete(1, 0) }
        assertEquals("from histor", line.toString())
        edit { commit("x") }
        edit { delete(3, 0) }
        assertEquals("from hist", line.toString())
    }

    @Test
    fun samsungRecomposesWhatWasCommitted() {
        edit { commit("helo") }
        edit { commit(" ") }
        edit {
            delete(1, 0)
            composeRegion(0, 4)
            commit("hello ")
        }
        assertEquals("hello ", line.toString())
    }

    @Test
    fun emojiAreOneCharacter() {
        edit { commit("a😀") }
        edit { delete(1, 0) }
        assertEquals("a", line.toString())
        edit { commit("👍🏽") }
        edit { deleteCodePoints(1, 0) }
        assertEquals("a👍", line.toString())
    }

    @Test
    fun aSharedHighSurrogateIsNotSplit() {
        edit { commit("😀") }
        edit { compose("x") }
        edit { reset() }
        edit { compose("😀") }
        edit { compose("😁") }
        assertEquals("-1😁", log.last())
    }

    @Test
    fun japaneseIsHeldBackUntilItIsDone() {
        shadow.holdComposing = true
        for (w in listOf("k", "か", "かn", "かん", "かんじ")) edit { compose(w) }
        assertEquals("", line.toString())
        assertEquals("かんじ", shadow.pending)
        edit { compose("漢字") }
        edit { commit("漢字") }
        assertEquals("漢字", line.toString())
        assertEquals("", shadow.pending)
        // A partly accepted phrase: some is committed, the rest goes on.
        edit {
            commit("今日")
            compose("は")
        }
        assertEquals("漢字今日", line.toString())
        assertEquals("は", shadow.pending)
        edit { finishComposing() }
        assertEquals("漢字今日は", line.toString())
    }

    @Test
    fun sentTextIsNotComposedAgainInTheOverlay() {
        shadow.holdComposing = true
        edit { commit("done") }
        edit { composeRegion(0, 4) }
        assertEquals("", shadow.pending)
        assertEquals("done", line.toString())
    }

    @Test
    fun movingTheCursorMovesTheShells() {
        edit { commit("abc") }
        assertFalse(shadow.select(3, 3))
        shadow.select(1, 1)
        assertEquals(-2, moved)
        edit { commit("x") }
        assertEquals("x", log.last())
    }

    @Test
    fun batchesAreOneChange() {
        edit { commit("foo") }
        edit {
            delete(3, 0)
            commit("bar")
        }
        assertEquals(listOf("foo", "-3bar"), log)
    }

    @Test
    fun longLinesAreForgottenAtTheStart() {
        repeat(3000) { edit { commit("a") } }
        assertEquals(3000, line.length)
        edit { delete(1, 0) }
        assertEquals(2999, line.length)
    }
}
