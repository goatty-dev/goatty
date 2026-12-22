package dev.goatty.mobile

import android.graphics.Bitmap
import android.graphics.Color
import dev.goatty.mobile.core.CellPos
import dev.goatty.mobile.terminal.TerminalOptions
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File
import kotlin.math.abs

/** Selecting text colors it, and moves nothing. Needs the test host, like [ShellTest]. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-420dpi", application = android.app.Application::class)
class SelectionLookTest {
    @Test
    fun selectingMovesNothing() {
        for (size in listOf(9f, 11f, 12f, 13f, 14f)) {
            val live = LiveShell(TerminalOptions(textSize = size, cursorBlink = false))
            val words = (1..40).joinToString(" ") { "word$it" }
            live.run("clear; printf '%s\\n' '$words' done-drawing") { it == "done-drawing" }
            val before = live.draw().copy(Bitmap.Config.ARGB_8888, false)
            val text = live.pane.screenText()
            val row = text.indexOfFirst { it.startsWith("word1") }
            live.pane.selectRange(CellPos(7u, row), CellPos(20u, row + 1))
            val after = live.draw()
            assertEquals("the text stays in its lines", text, live.pane.screenText())
            // Letters right of the selection, in its last line, are where they were.
            val cell = live.view.cellSize()!!
            val top = 16 + (row + 1) * cell.cellHeight.toInt()
            val left = 16 + 21 * cell.cellWidth.toInt() + 2
            var other = 0
            for (y in top until top + cell.cellHeight.toInt()) for (x in left until before.width) if (differs(before.getPixel(x, y), after.getPixel(x, y))) other++
            File("build/screens").mkdirs()
            if (size == 12f) for ((n, b) in listOf("select-before" to before, "select-after" to after)) {
                File("build/screens/$n.png").outputStream().use { b.compress(Bitmap.CompressFormat.PNG, 100, it) }
            }
            live.close()
            assertTrue("size $size: $other pixels right of the selection changed", other < 10)
        }
    }

    /** More than what a quarter of a pixel does to a letter's edge. */
    private fun differs(a: Int, b: Int) = abs(Color.green(a) - Color.green(b)) > 110
}
