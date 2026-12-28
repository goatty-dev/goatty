package dev.goatty.mobile

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Typeface
import dev.goatty.mobile.terminal.DisplayList
import dev.goatty.mobile.terminal.FontSet
import dev.goatty.mobile.terminal.GridPainter
import dev.goatty.mobile.terminal.Metrics
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File
import java.nio.file.Files
import kotlin.math.abs

/** Letters stay in their cells: the cursor, the selection and a finger only know cells. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], application = android.app.Application::class)
class GridTest {
    private val context: Context = RuntimeEnvironment.getApplication()
    private val fonts by lazy { FontSet.load(context.assets, null, emptyList()) }
    private val sizes = (16..80).map { it * 0.75f }

    @Test
    fun aLongRunEndsWhereItsCellsEnd() {
        val text = "the quick brown fox -> 0123456789 != jumps over it ".repeat(4).toCharArray()
        for (size in sizes) for (style in 0..3) for (ligatures in listOf(false, true)) {
            val m = Metrics(fonts, size, 1.2f, ligatures)
            val end = m.paint(style).getRunAdvance(text, 0, text.size, 0, text.size, false, text.size)
            assertTrue("the quick way works for size $size, style $style", m.even(style))
            assertEquals("size $size, style $style", (text.size * m.cellWidth).toFloat(), end, 1f)
        }
    }

    /** Where the ink of the last of [cells] letters is, in cells from the left. */
    private fun lastInk(m: Metrics, cells: Int, letter: Char): Float {
        val bitmap = Bitmap.createBitmap((cells + 2) * m.cellWidth, m.cellHeight, Bitmap.Config.ARGB_8888)
        val text = CharArray(cells) { if (it == cells - 1) letter else '.' }
        GridPainter({ _, _ -> false }, { _, _, _, _ -> FloatArray(0) })
            .run(Canvas(bitmap), m, 0f, cells, Color.WHITE, DisplayList.ASCII, text, 0, cells)
        var (sum, weight) = 0.0 to 0.0
        // Above the dots.
        for (x in 0 until bitmap.width) for (y in 0 until (m.baseline * 0.6f).toInt()) {
            val a = Color.alpha(bitmap.getPixel(x, y))
            sum += (x + 0.5) * a
            weight += a
        }
        return (sum / weight / m.cellWidth).toFloat()
    }

    @Test
    fun lettersFarRightSitLikeThoseOnTheLeft() {
        for (size in sizes) {
            val m = Metrics(fonts, size, 1.2f, false)
            val near = lastInk(m, 1, 'l')
            val far = lastInk(m, 100, 'l') - 99
            assertTrue("size $size: $near of a cell on the left, $far on the right", abs(near - far) < 0.08f)
        }
    }

    /** Fonts whose letters differ in width are drawn letter by letter. */
    @Test
    fun aFontThatIsNotMonospacedStaysInTheGridToo() {
        val file = File(Files.createTempDirectory("fonts").toFile(), "Inter.ttf")
        file.writeBytes(context.resources.openRawResource(R.font.inter_regular).use { it.readBytes() })
        assertTrue(!FontSet.isMonospaced(Typeface.createFromFile(file)))
        val m = Metrics(FontSet.load(context.assets, file, emptyList()), 30f, 1.2f, false)
        val far = lastInk(m, 100, 'M') - 99
        assertTrue("$far", far in 0.3f..0.7f)
    }
}
