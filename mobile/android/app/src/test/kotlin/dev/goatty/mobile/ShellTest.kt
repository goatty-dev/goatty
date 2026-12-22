package dev.goatty.mobile

import android.graphics.Bitmap
import android.graphics.Canvas
import android.view.View
import dev.goatty.mobile.core.App
import dev.goatty.mobile.core.AppConfig
import dev.goatty.mobile.core.CellSize
import dev.goatty.mobile.core.Host
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.QuestionKind
import dev.goatty.mobile.terminal.FontSet
import dev.goatty.mobile.terminal.PaneSource
import dev.goatty.mobile.terminal.TerminalOptions
import dev.goatty.mobile.terminal.TerminalView
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File
import java.nio.file.Files

/**
 * A real shell in the test host, drawn by the real view. Needs
 * `testhost/run.sh` and `GOATTY_TESTHOST=1`.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-420dpi", application = android.app.Application::class)
class ShellTest {
    private fun waitFor(what: String, seconds: Int = 20, done: () -> Boolean) {
        val end = System.nanoTime() + seconds * 1_000_000_000L
        while (!done()) {
            check(System.nanoTime() < end) { "$what took too long" }
            Thread.sleep(50)
        }
    }

    @Test
    fun drawsAShell() {
        assumeTrue(System.getenv("GOATTY_TESTHOST") == "1")
        val app = App(AppConfig(Files.createTempDirectory("core").toString(), "Test phone"), QuietPlatform)
        val id = app.saveHost(Host("", "testhost", "127.0.0.1", 2200u, "dev", null, null, false, null, 0uL), null)
        app.connect(id)
        waitFor("connecting") {
            for (q in app.questions()) app.answer(q.id, true, if (q.kind is QuestionKind.Login) listOf("goatty-test") else emptyList(), false)
            val phase = app.hosts().first().phase
            check(phase !is Phase.Failed) { "$phase" }
            phase == Phase.Connected
        }
        val activity = Robolectric.buildActivity(android.app.Activity::class.java).setup().get()
        val view = TerminalView(activity)
        activity.setContentView(view)
        view.apply(TerminalOptions(textSize = 12f, ligatures = true), FontSet.load(activity.assets, null, emptyList()))
        val exactly = { n: Int -> View.MeasureSpec.makeMeasureSpec(n, View.MeasureSpec.EXACTLY) }
        view.measure(exactly(1080), exactly(1500))
        view.layout(0, 0, 1080, 1500)
        val pane = app.openPane(id, null, view.cellSize() ?: CellSize(50u, 30u, 1u, 1u), null)
        view.show(PaneSource(pane))
        val script = """
            clear
            printf '\033[1mbold\033[0m \033[3mitalic\033[0m \033[4munderline\033[0m \033[4:3m\033[58;5;1mcurly\033[0m \033[9mstrike\033[0m \033[7minverse\033[0m\n'
            for i in 0 1 2 3 4 5 6 7; do printf "\033[4${'$'}{i}m   "; done; printf '\033[0m\n'
            for i in 0 1 2 3 4 5 6 7; do printf "\033[10${'$'}{i}m   "; done; printf '\033[0m\n'
            printf '┌──┬──┐ ╔══╦══╗ ╭──╮ ┏━━┓\n│  │  │ ║  ║  ║ │  │ ┃  ┃\n├──┼──┤ ╠══╬══╣ ╰──╯ ┗━━┛\n└──┴──┘ ╚══╩══╝ ╱╲╳ ┄┄┆\n'
            printf '▁▂▃▄▅▆▇█ ░▒▓ ▖▗▘▙▚▛▜▝▞▟ ⣿⡇⠿⠛⠉ \xee\x82\xb0\xee\x82\xb1\xee\x82\xb2\xee\x82\xb3 \xee\x82\xb4\xee\x82\xb6\n'
            printf '\xee\x82\xa0 main \xef\x80\x8c \xf3\xb0\x8a\xa4 \xef\x84\x93 | -> => != === >= www\n'
            printf '日本語 한국어 中文 😀 👩‍💻 é ä ñ ß ẅ\n'
            printf '\033_Ga=T,f=24,s=1,v=1,c=4,r=2;/wAA\033\\  \033]1337;File=inline=1;width=4;height=2:iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNgYPgPAAEDAQAIicLsAAAAAElFTkSuQmCC\007\n\n'
            printf '\033Pq#0;2;0;100;0#0!80~-!80~-!80~\033\\\n'
            echo done-drawing
        """.trimIndent()
        waitFor("the prompt") { pane.screenText().any { it.isNotBlank() } }
        pane.compose("bash -c '" + script.replace("'", "'\\''") + "'", true)
        waitFor("the output") { pane.screenText().any { it.trim() == "done-drawing" } }
        val bitmap = Bitmap.createBitmap(1080, 1500, Bitmap.Config.ARGB_8888)
        view.paneDirty()
        view.draw(Canvas(bitmap))
        val colors = IntArray(1080 * 1500).also { bitmap.getPixels(it, 0, 1080, 0, 0, 1080, 1500) }.toSet()
        // In Robolectric the two are the wrong way round: its bitmaps are BGRA in memory, a phone's are RGBA.
        assertTrue("kitty image", 0xffff0000.toInt() in colors)
        assertTrue("iTerm2 image", 0xff0000ff.toInt() in colors)
        assertTrue("sixel image", 0xff00ff00.toInt() in colors)
        // Compose doesn't keep a view inside its bounds: what's around it (the bars) must stay as it was.
        val around = Bitmap.createBitmap(1100, 1700, Bitmap.Config.ARGB_8888)
        Canvas(around).apply { translate(10f, 100f) }.let(view::draw)
        assertEquals("above", 0, around.getPixel(500, 99))
        assertEquals("below", 0, around.getPixel(500, 1601))
        assertNotEquals("the terminal", 0, around.getPixel(500, 101))
        File("build/screens").mkdirs()
        File("build/screens/shell.png").outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
        app.closePane(pane.id(), true)
        app.disconnect(id)
    }
}
