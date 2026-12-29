package dev.goatty.mobile

import android.os.SystemClock
import android.view.InputDevice
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.MotionEvent
import dev.goatty.mobile.core.CellPos
import dev.goatty.mobile.core.KeyInput
import dev.goatty.mobile.core.LinkMouse
import dev.goatty.mobile.core.MenuClick
import dev.goatty.mobile.terminal.TerminalHost
import dev.goatty.mobile.terminal.TerminalOptions
import dev.goatty.mobile.terminal.TerminalStatus
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowLooper
import java.util.concurrent.TimeUnit

/** Fingers and a mouse on a real shell: what adb can't do on a phone. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-420dpi", application = android.app.Application::class)
class TouchTest {
    private class Seen : TerminalHost {
        val all = mutableListOf<String>()
        var status: TerminalStatus? = null
        override fun onTap() { all += "tap" }
        override fun onLink(at: CellPos) { all += "link" }
        override fun onMenu(x: Float, y: Float) { all += "menu" }
        override fun onAction(action: String): Boolean = all.add(action)
        override fun shortcut(key: KeyInput): String? = null
        override fun onTextSize(size: Float, done: Boolean) { all += if (done) "size $size!" else "size $size" }
        override fun onSwipe(dx: Float) { (if (dx < 0) "to the left" else "to the right").let { if (all.lastOrNull() != it) all += it } }
        override fun onSwiped(velocity: Float?) { all += if (velocity == null) "given up" else "let go" }
        override fun onStatus(status: TerminalStatus) { this.status = status }
        override fun onRefused() { all += "refused" }
        override fun onPaste(text: String) { all += "paste $text" }
        override fun onTouched() {}
        override fun modifierHeld() = false
        override fun takeCtrl() = false
    }

    private lateinit var live: LiveShell
    private val seen = Seen()

    @Before
    fun start() {
        live = LiveShell()
        live.view.host = seen
    }

    @After
    fun end() {
        if (::live.isInitialized) live.close()
    }

    private fun after(ms: Long) = ShadowLooper.idleMainLooper(ms, TimeUnit.MILLISECONDS)

    /** A frame, and what the view tells afterwards. */
    private fun draw() {
        live.draw()
        after(1)
    }

    private var downAt = 0L

    private fun event(action: Int, points: List<Pair<Float, Float>>, tool: Int = MotionEvent.TOOL_TYPE_FINGER, buttons: Int = 0) {
        val source = if (tool == MotionEvent.TOOL_TYPE_MOUSE) InputDevice.SOURCE_MOUSE else InputDevice.SOURCE_TOUCHSCREEN
        val ids = points.indices.map { i -> MotionEvent.PointerProperties().apply { id = i; toolType = tool } }.toTypedArray()
        val at = points.map { (x, y) -> MotionEvent.PointerCoords().apply { this.x = x; this.y = y; pressure = 1f; size = 1f } }.toTypedArray()
        val e = MotionEvent.obtain(downAt, SystemClock.uptimeMillis(), action, points.size, ids, at, 0, buttons, 1f, 1f, 0, 0, source, 0)
        live.view.dispatchTouchEvent(e)
        e.recycle()
    }

    private val second = 1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT

    /** Two fingers go through these places, a pair per step. */
    private fun two(vararg steps: Pair<Pair<Float, Float>, Pair<Float, Float>>) {
        downAt = SystemClock.uptimeMillis()
        event(MotionEvent.ACTION_DOWN, listOf(steps[0].first))
        after(10)
        event(MotionEvent.ACTION_POINTER_DOWN or second, steps[0].toList())
        for (s in steps.drop(1)) {
            after(16)
            event(MotionEvent.ACTION_MOVE, s.toList())
            draw()
        }
        after(16)
        event(MotionEvent.ACTION_POINTER_UP or second, steps.last().toList())
        after(10)
        event(MotionEvent.ACTION_UP, listOf(steps.last().first))
    }

    private fun tap(x: Float, y: Float, times: Int = 1) = repeat(times) {
        downAt = SystemClock.uptimeMillis()
        event(MotionEvent.ACTION_DOWN, listOf(x to y))
        after(20)
        event(MotionEvent.ACTION_UP, listOf(x to y))
        after(60)
    }

    private fun drag(vararg at: Pair<Float, Float>, tool: Int = MotionEvent.TOOL_TYPE_FINGER, buttons: Int = 0) {
        downAt = SystemClock.uptimeMillis()
        event(MotionEvent.ACTION_DOWN, listOf(at[0]), tool, buttons)
        for (p in at.drop(1)) {
            after(16)
            event(MotionEvent.ACTION_MOVE, listOf(p), tool, buttons)
            draw()
        }
        after(200)
        event(MotionEvent.ACTION_UP, listOf(at.last()), tool)
    }

    /** The middle of the line on screen that says [text]. */
    private fun lineAt(text: String): Float {
        val row = live.pane.screenText().indexOfFirst { it.trim() == text }
        check(row >= 0) { "no $text in ${live.pane.screenText()}" }
        return (row + 0.5f) * live.view.height / live.pane.screenText().size
    }

    @Test
    fun twoFingers() {
        two((300f to 700f) to (600f to 700f))
        assertEquals("a tap opens the menu", listOf("menu"), seen.all)
        seen.all.clear()

        two((400f to 700f) to (600f to 700f), (350f to 700f) to (650f to 700f), (300f to 700f) to (700f to 700f), (200f to 700f) to (800f to 700f))
        assertTrue("apart is bigger: ${seen.all}", seen.all.last().let { it.endsWith("!") && it.removePrefix("size ").removeSuffix("!").toFloat() > 14f })
        seen.all.clear()
        live.options(TerminalOptions(textSize = 12f, pinchZoom = false))
        two((400f to 700f) to (600f to 700f), (200f to 700f) to (800f to 700f))
        assertTrue("pinching can be switched off: ${seen.all}", seen.all.none { it.startsWith("size") })
    }

    @Test
    fun history() {
        live.run("seq 1 500") { it == "500" }
        two((300f to 300f) to (600f to 300f), (300f to 500f) to (600f to 500f), (300f to 900f) to (600f to 900f))
        after(300)
        draw()
        assertTrue("two fingers scroll back: ${seen.status}", seen.status!!.offset > 5)
        live.view.scrollToBottom()
        draw()
        assertEquals(0, seen.status!!.offset)
        drag(300f to 300f, 300f to 500f, 300f to 900f)
        after(300)
        draw()
        assertTrue("so does one", seen.status!!.offset > 5)
    }

    @Test
    fun taps() {
        live.run("clear; echo one two three") { it == "one two three" }
        val y = lineAt("one two three")
        tap(60f, y)
        assertEquals(listOf("tap"), seen.all)
        after(1000)
        tap(20f, y, 2)
        assertEquals("one", live.pane.selectionText()?.trim())
        after(1000)
        draw()
        tap(700f, y)
        after(1000)
        draw()
        tap(20f, y, 3)
        assertEquals("one two three", live.pane.selectionText()?.trim())
        seen.all.clear()
        live.pane.clearSelection()
        draw()
        after(1000)
        drag(900f to 700f, 600f to 700f, 200f to 700f)
        assertEquals("sideways is for the tabs", listOf("to the left", "let go"), seen.all)
    }

    @Test
    fun programs() {
        // Click and wheel reports, spelled out by cat.
        live.run("printf '\\033[?1000h\\033[?1006h'; echo mouse-on; cat -v") { it == "mouse-on" }
        waitFor("the mouse mode") { live.pane.view().usesMouse }
        tap(300f, 700f)
        waitFor("a click") { live.pane.screenText().any { "[<0;" in it && it.trim().endsWith("m") } }
        assertEquals("and the keyboard", listOf("tap"), seen.all)
        two((300f to 700f) to (500f to 700f))
        waitFor("a right click") { live.pane.screenText().any { "[<2;" in it } }
        drag(300f to 400f, 300f to 600f, 300f to 900f)
        waitFor("the wheel") { live.pane.screenText().any { "[<64;" in it } }
        // Fingers for the text, on request.
        live.options(TerminalOptions(textSize = 12f, touchProgram = false))
        after(1000)
        draw()
        val before = live.pane.screenText()
        tap(300f, 700f)
        Thread.sleep(300)
        assertEquals(before, live.pane.screenText())
        two((300f to 700f) to (500f to 700f))
        assertEquals("menu", seen.all.last())
    }

    @Test
    fun aRealKeyboard() {
        live.run("clear; echo ready; cat") { it == "ready" }
        val keys = KeyCharacterMap.load(KeyCharacterMap.VIRTUAL_KEYBOARD)
        val events = keys.getEvents("ls /etc | wc".toCharArray())
        assertTrue("never waits for the keyboard app", events.all(live.view::dispatchKeyEventPreIme))
        waitFor("the text") { live.pane.screenText().any { it.trim() == "ls /etc | wc" } }
        val ctrl = KeyEvent(0, 0, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_CTRL_LEFT, 0, KeyEvent.META_CTRL_ON or KeyEvent.META_CTRL_LEFT_ON)
        assertTrue("nor does it see half of Ctrl+D", live.view.dispatchKeyEventPreIme(ctrl))
        assertFalse("back closes the keyboard first", live.view.dispatchKeyEventPreIme(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK)))
        live.options(TerminalOptions(textSize = 12f, composing = true))
        assertFalse("composing needs it", live.view.dispatchKeyEventPreIme(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_A)))
    }

    @Test
    fun aMouse() {
        live.run("clear; echo one two three") { it == "one two three" }
        val y = lineAt("one two three")
        val mouse = MotionEvent.TOOL_TYPE_MOUSE
        drag(12f to y, 300f to y, 700f to y, tool = mouse, buttons = MotionEvent.BUTTON_PRIMARY)
        assertEquals("one two three", live.pane.selectionText()?.trim())
        seen.all.clear()
        drag(500f to 700f, tool = mouse, buttons = MotionEvent.BUTTON_SECONDARY)
        assertEquals(listOf("menu"), seen.all)

        live.pane.clearSelection()
        live.run("seq 1 500") { it == "500" }
        val at = MotionEvent.PointerCoords().apply { x = 300f; this.y = 300f; setAxisValue(MotionEvent.AXIS_VSCROLL, 1f) }
        val id = MotionEvent.PointerProperties().apply { toolType = mouse }
        val now = SystemClock.uptimeMillis()
        live.view.dispatchGenericMotionEvent(MotionEvent.obtain(now, now, MotionEvent.ACTION_SCROLL, 1, arrayOf(id), arrayOf(at), 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_MOUSE, 0))
        after(300)
        draw()
        assertEquals("a click of the wheel", 3, seen.status!!.offset)
    }

    @Test
    fun mouseSettings() {
        live.run("clear; echo one two three; echo https://example.org/x") { it == "https://example.org/x" }
        val mouse = MotionEvent.TOOL_TYPE_MOUSE
        val (y, link) = lineAt("one two three") to lineAt("https://example.org/x")
        drag(500f to 700f, tool = mouse, buttons = MotionEvent.BUTTON_TERTIARY)
        assertEquals("the middle button pastes", listOf("paste"), seen.all)
        seen.all.clear()
        drag(100f to link, tool = mouse, buttons = MotionEvent.BUTTON_PRIMARY)
        assertEquals("a link needs Ctrl", emptyList<String>(), seen.all)
        after(1000)

        live.options(TerminalOptions(textSize = 12f, linkMouse = LinkMouse.CLICK, middleClickPastes = false, autoCopy = true, menuClick = MenuClick.PASTE, touchpadSpeed = 200))
        drag(500f to 700f, tool = mouse, buttons = MotionEvent.BUTTON_TERTIARY)
        assertEquals("or not", emptyList<String>(), seen.all)
        drag(100f to link, tool = mouse, buttons = MotionEvent.BUTTON_PRIMARY)
        assertEquals("nor does a link", listOf("link"), seen.all)
        seen.all.clear()
        after(1000)
        drag(12f to y, 300f to y, tool = mouse, buttons = MotionEvent.BUTTON_PRIMARY)
        assertEquals("selecting copies", listOf("auto_copy"), seen.all)
        seen.all.clear()
        drag(500f to 700f, tool = mouse, buttons = MotionEvent.BUTTON_SECONDARY)
        assertEquals("the right button copies a selection", listOf("copy"), seen.all)

        live.pane.clearSelection()
        live.run("seq 1 500") { it == "500" }
        // Half a notch, as from a trackpad, at twice the speed.
        val at = MotionEvent.PointerCoords().apply { x = 300f; this.y = 300f; setAxisValue(MotionEvent.AXIS_VSCROLL, 0.5f) }
        val id = MotionEvent.PointerProperties().apply { toolType = mouse }
        val now = SystemClock.uptimeMillis()
        live.view.dispatchGenericMotionEvent(MotionEvent.obtain(now, now, MotionEvent.ACTION_SCROLL, 1, arrayOf(id), arrayOf(at), 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_MOUSE, 0))
        after(300)
        draw()
        assertEquals(3, seen.status!!.offset)
    }
}
