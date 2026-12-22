package dev.goatty.mobile.terminal

/**
 * What the keyboard app believes the text field holds, and what of it the
 * terminal got. Keyboards edit that text in all kinds of ways (they replace
 * a word, or take a letter back to put another in); a terminal only knows
 * typing and Backspace. After every edit, [flush] tells the difference.
 */
class ImeShadow(
    /** Takes back [delete] characters, then types [text]. */
    private val send: (delete: Int, text: String) -> Unit,
    /** The cursor moved by so many characters. */
    private val move: (Int) -> Unit = {},
) {
    private val text = StringBuilder()
    private var sent = ""
    private var extraDeletes = 0

    /** Only finished words are sent; the rest is shown at the cursor. */
    var holdComposing = false
        set(value) {
            field = value
            reset()
        }

    var selectionStart = 0
        private set
    var selectionEnd = 0
        private set

    /** -1: nothing is being composed. */
    var composingStart = -1
        private set
    var composingEnd = -1
        private set

    val length get() = text.length

    /** What's composed and not sent yet. */
    val pending: String get() = if (holdComposing && composingStart >= 0) text.substring(composingStart, composingEnd) else ""

    /** The cursor inside [pending]. */
    val pendingCursor: Int get() = if (pending.isEmpty()) 0 else (selectionEnd - composingStart).coerceIn(0, pending.length)

    fun before(n: Int): String = text.substring((selectionStart - n.coerceAtLeast(0)).coerceAtLeast(0), selectionStart)

    fun after(n: Int): String = text.substring(selectionEnd, (selectionEnd + n.coerceAtLeast(0)).coerceAtMost(text.length))

    fun selected(): String = text.substring(selectionStart, selectionEnd)

    fun all(): String = text.toString()

    /** Something else was typed, or the program changed: start afresh. */
    fun reset() {
        text.setLength(0)
        sent = ""
        extraDeletes = 0
        selectionStart = 0
        selectionEnd = 0
        endComposing()
    }

    /** Finished text at the cursor, instead of what's being composed. */
    fun commit(s: CharSequence, cursor: Int = 1) {
        replace(s, cursor)
        endComposing()
    }

    fun compose(s: CharSequence, cursor: Int = 1) {
        val start = replace(s, cursor)
        if (s.isEmpty()) {
            endComposing()
        } else {
            composingStart = start
            composingEnd = start + s.length
        }
    }

    /** What's there already is being composed again. */
    fun composeRegion(start: Int, end: Int) {
        val a = minOf(start, end).coerceIn(0, text.length)
        val b = maxOf(start, end).coerceIn(0, text.length)
        // What the terminal has can't be taken back while composing in an
        // overlay: only Direct mode follows such edits.
        if (a == b || (holdComposing && a < sent.length)) endComposing() else {
            composingStart = a
            composingEnd = b
        }
    }

    fun finishComposing() = endComposing()

    private fun endComposing() {
        composingStart = -1
        composingEnd = -1
    }

    private fun replace(s: CharSequence, cursor: Int): Int {
        val composing = composingStart >= 0
        val a = if (composing) composingStart else selectionStart
        val b = if (composing) composingEnd else selectionEnd
        text.replace(a, b, s.toString())
        val at = if (cursor > 0) a + s.length + cursor - 1 else a + cursor
        selectionStart = at.coerceIn(0, text.length)
        selectionEnd = selectionStart
        return a
    }

    fun replaceRange(start: Int, end: Int, s: CharSequence) {
        endComposing()
        selectionStart = minOf(start, end).coerceIn(0, text.length)
        selectionEnd = maxOf(start, end).coerceIn(0, text.length)
        commit(s)
    }

    /** Deletes around the cursor, counted in UTF-16 units. */
    fun delete(before: Int, after: Int) {
        val end = (selectionEnd + after.coerceAtLeast(0)).coerceAtMost(text.length)
        if (end > selectionEnd) {
            text.delete(selectionEnd, end)
            shiftComposing(selectionEnd, end)
        }
        if (before <= 0) return
        val start = whole((selectionStart - before).coerceAtLeast(0))
        // The keyboard forgot what it wrote, but the shell's line goes on.
        extraDeletes += before - (selectionStart - start).coerceAtMost(before)
        if (start < selectionStart) {
            text.delete(start, selectionStart)
            shiftComposing(start, selectionStart)
            val gone = selectionStart - start
            selectionStart -= gone
            selectionEnd -= gone
        }
    }

    /** The same, counted in characters. */
    fun deleteCodePoints(before: Int, after: Int) {
        val have = Character.codePointCount(text, 0, selectionStart)
        val units = if (before <= have) selectionStart - Character.offsetByCodePoints(text, selectionStart, -before) else selectionStart + before - have
        val rest = Character.codePointCount(text, selectionEnd, text.length)
        delete(units, Character.offsetByCodePoints(text, selectionEnd, minOf(after, rest)) - selectionEnd)
    }

    private fun shiftComposing(from: Int, to: Int) {
        if (composingStart < 0) return
        val at = { i: Int -> if (i <= from) i else maxOf(from, i - (to - from)) }
        composingStart = at(composingStart)
        composingEnd = at(composingEnd)
        if (composingStart == composingEnd) endComposing()
    }

    /** Never half of a surrogate pair. */
    private fun whole(i: Int) = if (i in 1 until text.length && text[i].isLowSurrogate() && text[i - 1].isHighSurrogate()) i - 1 else i

    /**
     * The keyboard moved the cursor (a swipe over the space bar). Returns
     * false if it only confirmed where it is.
     */
    fun select(start: Int, end: Int): Boolean {
        val a = minOf(start, end).coerceIn(0, text.length)
        val b = maxOf(start, end).coerceIn(0, text.length)
        if (a == selectionStart && b == selectionEnd) return false
        if (a == b && pending.isEmpty()) {
            flush()
            val steps = if (a >= selectionEnd) Character.codePointCount(text, selectionEnd, a) else -Character.codePointCount(text, a, selectionEnd)
            move(steps)
            // From here on the text on both sides is the shell's business.
            reset()
            return true
        }
        selectionStart = a
        selectionEnd = b
        return true
    }

    /** Send what changed since the last time. */
    fun flush() {
        val extra = extraDeletes
        extraDeletes = 0
        val target = if (holdComposing && composingStart >= 0) text.removeRange(composingStart, composingEnd).toString() else text.toString()
        if (target == sent && extra == 0) return
        var same = target.commonPrefixWith(sent).length
        if (same in 1 until maxOf(target.length, sent.length) && target[same - 1].isHighSurrogate()) same--
        val gone = Character.codePointCount(sent, same, sent.length)
        val fresh = target.substring(same)
        sent = target
        // What was deleted beyond the known text comes before all of it.
        if (gone + extra > 0 || fresh.isNotEmpty()) send(gone + extra, fresh)
        if (fresh.any { it == '\n' || it == '\t' }) {
            val open = pending
            reset()
            if (open.isNotEmpty()) compose(open)
        } else if (text.length > LIMIT && pending.isEmpty()) {
            forgetStart()
        }
    }

    private fun forgetStart() {
        val cut = whole(text.length - LIMIT / 2)
        text.delete(0, cut)
        sent = text.toString()
        selectionStart = (selectionStart - cut).coerceAtLeast(0)
        selectionEnd = (selectionEnd - cut).coerceAtLeast(0)
        endComposing()
    }

    private companion object {
        const val LIMIT = 2000
    }
}
