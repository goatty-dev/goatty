package dev.goatty.mobile.terminal

import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * A frame from the core, as `render.rs` lays it out: a header, a table of
 * rows, the contents of rows the last frame didn't have, images and text.
 */
class DisplayList {
    private var buffer: ByteBuffer = allocate(64 * 1024)
    var words = IntArray(16 * 1024)
        private set
    var text = CharArray(8 * 1024)
        private set
    var valid = false
        private set

    /**
     * Reads the next frame with [pull], which works like
     * [dev.goatty.mobile.core.Native.frame]. False when the pane is gone.
     */
    fun read(pull: (ByteBuffer) -> Int): Boolean {
        var size = pull(buffer)
        while (size < 0) {
            buffer = allocate(-size + -size / 2)
            size = pull(buffer)
        }
        if (size == 0) return false
        val head = buffer.asIntBuffer()
        check(head[0] == MAGIC) { "not a frame" }
        val textAt = head[TEXT]
        val count = textAt / 4
        if (words.size < count) words = IntArray(count + count / 2)
        head.get(words, 0, count)
        val units = head(TEXT_LEN)
        if (text.size < units) text = CharArray(units + units / 2)
        buffer.position(textAt)
        buffer.slice().order(ByteOrder.nativeOrder()).asCharBuffer().get(text, 0, units)
        buffer.position(0)
        valid = true
        return true
    }

    fun clear() {
        valid = false
    }

    private fun head(i: Int) = words[i]

    val flags get() = head(FLAGS)
    val cols get() = head(COLS)
    val rows get() = head(ROWS)

    /** Rows before the viewport's first one, for scrolling smoothly. */
    val above get() = head(ABOVE)
    val displayOffset get() = head(DISPLAY_OFFSET)
    val history get() = head(HISTORY)
    val unfetched get() = head(UNFETCHED)
    val background get() = head(BACKGROUND)

    /** -1: hidden. */
    val cursorCol get() = head(CURSOR_COL)
    val cursorRow get() = head(CURSOR_ROW)
    val cursorShape get() = head(CURSOR_SHAPE)
    val cursorColor get() = head(CURSOR_COLOR)
    val cursorCells get() = head(CURSOR_CELLS)
    val cursorText get() = head(CURSOR_TEXT)
    val cursorTextLen get() = head(CURSOR_TEXT_LEN)
    val cursorTextStyle get() = head(CURSOR_TEXT_STYLE)
    val cursorTextColor get() = head(CURSOR_TEXT_COLOR)

    /** Where typed text goes, also while the cursor is hidden; -1: nowhere. */
    val caretCol get() = head(CARET_COL)
    val caretRow get() = head(CARET_ROW)
    val stateSeq get() = head(STATE_SEQ)

    /** Milliseconds until predicted characters give up; -1: there are none. */
    val predictionMs get() = head(PREDICTION_MS)

    val watching get() = flags and FLAG_WATCHING != 0
    val connected get() = flags and FLAG_CONNECTED != 0
    val newOutput get() = flags and FLAG_NEW_OUTPUT != 0
    val hasSelection get() = flags and FLAG_SELECTION != 0
    val selectionStartCol get() = head(SELECTION)
    val selectionStartRow get() = head(SELECTION + 1)
    val selectionEndCol get() = head(SELECTION + 2)
    val selectionEndRow get() = head(SELECTION + 3)

    /** Rows in the table: [above] and then [rows]. */
    val tableRows get() = head(TABLE_ROWS)

    fun rowHash(i: Int): Long {
        val at = head(TABLE) + i * 3
        return (words[at].toLong() and 0xffffffffL) or (words[at + 1].toLong() shl 32)
    }

    /** Where the row's contents start in [words]; 0: as in the last frame. */
    fun rowContents(i: Int) = words[head(TABLE) + i * 3 + 2]

    val imageCount get() = head(IMAGE_COUNT)

    /** The first of an image's [IMAGE_WORDS] words. */
    fun image(i: Int) = head(IMAGES) + i * IMAGE_WORDS

    companion object {
        const val MAGIC = 0x474d4631
        private const val FLAGS = 3
        private const val COLS = 4
        private const val ROWS = 5
        private const val ABOVE = 6
        private const val DISPLAY_OFFSET = 7
        private const val HISTORY = 8
        private const val CURSOR_COL = 9
        private const val CURSOR_ROW = 10
        private const val CURSOR_SHAPE = 11
        private const val CURSOR_COLOR = 12
        private const val CURSOR_CELLS = 13
        private const val CURSOR_TEXT = 14
        private const val CURSOR_TEXT_LEN = 15
        private const val CURSOR_TEXT_STYLE = 16
        private const val CURSOR_TEXT_COLOR = 17
        private const val BACKGROUND = 18
        private const val CARET_COL = 19
        private const val CARET_ROW = 20
        private const val SELECTION = 22
        private const val STATE_SEQ = 26
        private const val TABLE = 27
        private const val TABLE_ROWS = 28
        private const val IMAGES = 29
        private const val IMAGE_COUNT = 30
        private const val TEXT = 31
        private const val TEXT_LEN = 32
        private const val PREDICTION_MS = 33
        private const val UNFETCHED = 34

        private const val FLAG_WATCHING = 1 shl 1
        private const val FLAG_SELECTION = 1 shl 2
        private const val FLAG_NEW_OUTPUT = 1 shl 3
        private const val FLAG_CONNECTED = 1 shl 4

        const val IMAGE_WORDS = 13
        const val BOLD = 1
        const val ITALIC = 2
        const val UNDERLINE = 4
        const val UNDERCURL = 8
        const val STRIKE = 16

        /** One character per cell, all of them ASCII. */
        const val ASCII = 32

        private fun allocate(bytes: Int): ByteBuffer = ByteBuffer.allocateDirect(bytes).order(ByteOrder.nativeOrder())
    }
}
