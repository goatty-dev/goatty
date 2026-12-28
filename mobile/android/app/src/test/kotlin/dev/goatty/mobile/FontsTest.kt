package dev.goatty.mobile

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Typeface
import android.net.Uri
import dev.goatty.mobile.core.App
import dev.goatty.mobile.core.AppConfig
import dev.goatty.mobile.core.CoreException
import dev.goatty.mobile.core.FontFiles
import dev.goatty.mobile.terminal.FontSet
import dev.goatty.mobile.terminal.Metrics
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File
import java.nio.file.Files

/** Fonts and key bars people bring along. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], application = android.app.Application::class)
class FontsTest {
    private val context: Context = RuntimeEnvironment.getApplication()

    private fun file(name: String, bytes: ByteArray): Uri =
        Uri.fromFile(File(Files.createTempDirectory("fonts").toFile(), name).apply { writeBytes(bytes) })

    private fun inter() = file("Inter.ttf", context.resources.openRawResource(R.font.inter_regular).use { it.readBytes() })

    private fun drawn(text: String, face: Typeface = Typeface.DEFAULT, paint: Paint = Paint().apply { typeface = face; textSize = 40f }): Bitmap =
        Bitmap.createBitmap(300, 60, Bitmap.Config.ARGB_8888).also { Canvas(it).drawText(text, 5f, 45f, paint) }

    @Test
    fun importedFontsAreUsedAndIconsStay() {
        val mono = context.assets.open("fonts/JetBrainsMonoNerdFont-Bold.ttf").use { it.readBytes() }
        val font = FontFiles.import(context, file("My Mono-Regular.ttf", mono))
        assertTrue(font.monospaced)
        assertEquals("My Mono", FontFiles.label(font.name))
        val sans = FontFiles.import(context, inter())
        assertFalse(sans.monospaced)
        assertEquals(listOf("Inter.ttf", "My Mono-Regular.ttf"), FontFiles.all(context))

        val bundled = FontFiles.set(context, null, emptyList())
        val own = FontFiles.set(context, font.name, emptyList())
        assertFalse("the imported font is drawn", drawn("Hello", own.face(0)).sameAs(drawn("Hello", bundled.face(0))))

        // Icons a font lacks come from goatty's. (Inter has signs of its own for some of them, those win, as on the desktop.)
        val interOnly = Paint().apply { typeface = Typeface.createFromFile(FontFiles.file(context, sans.name)!!) }
        val icon = (0xf000..0xf2ff).map { it.toChar().toString() }.filterNot(interOnly::hasGlyph).take(5).joinToString("")
        assertEquals(5, icon.length)
        val withSans = FontSet.load(context.assets, FontFiles.file(context, sans.name), emptyList())
        assertFalse(drawn("Hello", withSans.face(0)).sameAs(drawn("Hello", bundled.face(0))))
        assertTrue("icons", drawn(icon, withSans.face(0)).sameAs(drawn(icon, bundled.face(0))))

        FontFiles.delete(context, font.name)
        FontFiles.delete(context, sans.name)
        assertTrue("a font that's gone", drawn("Hello", FontFiles.set(context, font.name, emptyList()).face(0)).sameAs(drawn("Hello", bundled.face(0))))
    }

    /** A sign goatty's font lacks: the fallback is asked before the phone's own fonts. */
    @Test
    fun fallbacksFillGaps() {
        val sans = FontFiles.import(context, inter())
        val bundled = FontFiles.set(context, null, emptyList()).face(0)
        val interOnly = Typeface.createFromFile(FontFiles.file(context, sans.name)!!)
        val with = FontFiles.set(context, null, listOf(sans.name)).face(0)
        val gap = (0x2000..0x2bff).map { it.toChar().toString() }.first {
            Paint().apply { typeface = interOnly }.hasGlyph(it) && !drawn(it, bundled).sameAs(drawn(it, interOnly)) && drawn(it, with).sameAs(drawn(it, interOnly))
        }
        assertTrue(gap.isNotEmpty())
        FontFiles.delete(context, sans.name)
    }

    @Test
    fun otherFilesAreRefused() {
        val e = assertThrows(IllegalArgumentException::class.java) { FontFiles.import(context, file("notes.txt", "hello".toByteArray())) }
        assertTrue(e.message!!, "isn't a font" in e.message!!)
        assertThrows(IllegalArgumentException::class.java) { FontFiles.import(context, file("empty.ttf", ByteArray(0))) }
        assertThrows(IllegalArgumentException::class.java) { FontFiles.import(context, file("broken.ttf", byteArrayOf(0, 1, 0, 0) + ByteArray(50) { 7 })) }
        assertEquals(emptyList<String>(), FontFiles.all(context))
        assertNull(FontFiles.file(context, "../fonts"))
    }

    @Test
    fun ligaturesAreAChoice() {
        val fonts = FontFiles.set(context, null, emptyList())
        val (on, off) = listOf(true, false).map { Metrics(fonts, 40f, 1.2f, it) }
        val draw = { m: Metrics, text: String -> drawn(text, paint = m.paint(0)) }
        assertFalse(draw(on, "->").sameAs(draw(off, "->")))
        assertTrue(draw(on, "ab").sameAs(draw(off, "ab")))
        assertEquals("the grid stays", off.cellWidth, on.cellWidth)
    }

    @Test
    fun keyBarsCanBeShared() {
        val from = App(AppConfig(Files.createTempDirectory("a").toString(), "One"), QuietPlatform)
        val to = App(AppConfig(Files.createTempDirectory("b").toString(), "Two"), QuietPlatform)
        val mine = from.keyLayout().let { it.copy(rows = it.rows.reversed(), more = it.more.drop(1)) }
        from.setKeyLayout(mine)
        to.setKeyLayout(to.parseKeyLayout(from.exportKeyLayout()))
        assertEquals(mine, to.keyLayout())
        assertThrows(CoreException::class.java) { to.parseKeyLayout("not a layout") }
        assertEquals("a mistake changes nothing", mine, to.keyLayout())
    }
}
