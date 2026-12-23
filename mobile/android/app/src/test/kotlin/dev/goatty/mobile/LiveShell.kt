package dev.goatty.mobile

import android.graphics.Bitmap
import android.graphics.Canvas
import android.view.View
import android.view.ViewGroup
import dev.goatty.mobile.core.App
import dev.goatty.mobile.core.AppConfig
import dev.goatty.mobile.core.CellSize
import dev.goatty.mobile.core.Host
import dev.goatty.mobile.core.Pane
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.QuestionKind
import dev.goatty.mobile.core.Way
import dev.goatty.mobile.terminal.FontSet
import dev.goatty.mobile.terminal.PaneSource
import dev.goatty.mobile.terminal.TerminalOptions
import dev.goatty.mobile.terminal.TerminalView
import java.nio.file.Files
import java.util.concurrent.TimeUnit
import org.junit.Assume.assumeTrue
import org.robolectric.Robolectric
import org.robolectric.shadows.ShadowLooper

fun waitFor(what: String, seconds: Int = 20, done: () -> Boolean) {
    val end = System.nanoTime() + seconds * 1_000_000_000L
    while (!done()) {
        check(System.nanoTime() < end) { "$what took too long" }
        Thread.sleep(50)
    }
}

/** A real shell in the test host, in the real view. Needs `testhost/run.sh` and `GOATTY_TESTHOST=1`; skips the test otherwise. */
class LiveShell(options: TerminalOptions = TerminalOptions(textSize = 12f)) {
    private val app: App
    private val host: String
    val view: TerminalView
    val pane: Pane
    private val fonts: FontSet
    private val bitmap: Bitmap

    init {
        assumeTrue(System.getenv("GOATTY_TESTHOST") == "1")
        app = App(AppConfig(Files.createTempDirectory("core").toString(), "Test phone"), QuietPlatform)
        host = app.saveHost(Host("", "testhost", "127.0.0.1", 2200u, "dev", null, null, false, null, 0uL, way = Way.GOATTYD), null)
        app.connect(host)
        waitFor("connecting") {
            for (q in app.questions()) app.answer(q.id, true, if (q.kind is QuestionKind.Login) listOf("goatty-test") else emptyList(), false)
            val phase = app.hosts().first().phase
            check(phase !is Phase.Failed && phase !is Phase.NeedsDaemon) { "$phase" }
            phase == Phase.Connected
        }
        val activity = Robolectric.buildActivity(android.app.Activity::class.java).setup().get()
        view = TerminalView(activity)
        activity.setContentView(view, ViewGroup.LayoutParams(1080, 1500))
        fonts = FontSet.load(activity.assets, null, emptyList())
        view.apply(options, fonts)
        val exactly = { n: Int -> View.MeasureSpec.makeMeasureSpec(n, View.MeasureSpec.EXACTLY) }
        view.measure(exactly(1080), exactly(1500))
        view.layout(0, 0, 1080, 1500)
        bitmap = Bitmap.createBitmap(1080, 1500, Bitmap.Config.ARGB_8888)
        pane = app.openPane(host, null, view.cellSize() ?: CellSize(50u, 30u, 1u, 1u), null)
        view.show(PaneSource(pane))
        // The view was resized by hand, and a new width waits for animations to end.
        ShadowLooper.idleMainLooper(1, TimeUnit.SECONDS)
        waitFor("the prompt") { pane.screenText().any { it.isNotBlank() } }
    }

    fun options(options: TerminalOptions) = view.apply(options, fonts)

    /** Run a command and wait until a line on screen is what [until] wants. */
    fun run(command: String, until: (String) -> Boolean) {
        pane.compose(command, true)
        waitFor(command) { pane.screenText().any { until(it.trim()) } }
        draw()
    }

    /** What a frame on a phone does: fetch what's new and draw it. */
    fun draw(): Bitmap {
        view.paneDirty()
        view.draw(Canvas(bitmap))
        return bitmap
    }

    fun close() {
        view.show(null)
        app.closePane(pane.id(), true)
        app.disconnect(host)
    }
}
