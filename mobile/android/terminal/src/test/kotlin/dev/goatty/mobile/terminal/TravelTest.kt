package dev.goatty.mobile.terminal

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

private const val LINE = 40f
private const val GIVE = 200f

class TravelTest {
    /** A terminal with [history] lines over it, scrolled by a finger like the view does it. */
    private class Text(var history: Int, var offset: Int = 0) {
        val travel = Travel().apply { give = GIVE }

        /** Where the newest line is, in pixels from its place. Never jumps. */
        val y get() = offset * LINE + travel.fraction + travel.pull

        fun drag(dy: Float) {
            val left = travel.loosen(dy)
            if (left == 0f) return
            val step = travel.by(left, LINE, history - offset, offset)
            offset += step.lines
            if (step.rest != 0f) travel.pullOn(step.rest)
        }

        fun fling(dy: Float): Boolean {
            val step = travel.by(dy, LINE, history - offset, offset)
            offset += step.lines
            return step.rest == 0f
        }
    }

    @Test
    fun followsTheFingerBetweenLines() {
        val t = Text(100)
        var way = 0f
        for (dy in listOf(7f, 33f, 40f, 95f, -20f, 3f, -61f)) {
            t.drag(dy)
            way += dy
            assertEquals(way, t.y, 0.1f)
            assertTrue(t.travel.fraction >= 0f && t.travel.fraction <= LINE)
        }
    }

    /** What flickered: at the first line the text went down line by line and snapped back. */
    @Test
    fun pastTheFirstLineItOnlyGivesWay() {
        val t = Text(history = 10, offset = 9)
        var last = t.y
        var step = Float.MAX_VALUE
        repeat(200) {
            t.drag(13f)
            assertTrue("$last to ${t.y}", t.y >= last)
            if (t.travel.pull > 0f) {
                assertTrue("less and less", t.y - last <= step + 0.01f)
                step = t.y - last
            }
            last = t.y
            assertTrue(t.travel.fraction < LINE)
        }
        assertEquals(10, t.offset)
        assertEquals(0f, t.travel.fraction, 0f)
        assertTrue(t.travel.pull > GIVE / 2 && t.travel.pull < GIVE)
    }

    @Test
    fun pastTheLastLineToo() {
        val t = Text(history = 10, offset = 0)
        repeat(50) { t.drag(-20f) }
        assertEquals(0, t.offset)
        assertEquals(0f, t.travel.fraction, 0f)
        assertTrue(t.travel.pull < -GIVE / 2)
        // The way back is the same, and then it scrolls again.
        repeat(50) { t.drag(20f) }
        assertEquals(0f, t.y, 0.5f)
        t.drag(50f)
        assertEquals(50f, t.y, 0.5f)
    }

    @Test
    fun aFlingStopsDeadAtTheEnd() {
        val t = Text(history = 3)
        assertTrue(t.fling(100f))
        assertFalse(t.fling(100f))
        assertEquals(3 * LINE, t.y, 0f)
        repeat(5) {
            assertFalse(t.fling(100f))
            assertEquals(3 * LINE, t.y, 0f)
        }
    }

    @Test
    fun springsBackWithoutSwinging() {
        val t = Text(history = 0)
        t.drag(300f)
        var last = t.travel.pull
        t.travel.release(1000)
        var now = 1000L
        while (t.travel.spring(now)) {
            assertTrue(t.travel.pull in 0f..last)
            last = t.travel.pull
            now += 8
        }
        assertEquals(0f, t.y, 0f)
        assertTrue("took ${now - 1000}", now - 1000 in 100..500)
    }

    @Test
    fun aFlingsRestIsSmall() {
        val t = Text(history = 0)
        t.travel.release(0, t.travel.bump(30_000f))
        var most = 0f
        var now = 0L
        while (t.travel.spring(now)) {
            most = maxOf(most, t.travel.pull)
            now += 8
        }
        assertTrue("$most", most > 5f && most < GIVE / 2)
    }

    @Test
    fun aFingerCatchesItOnTheWayBack() {
        val t = Text(history = 0)
        t.drag(200f)
        t.travel.release(0)
        t.travel.spring(40)
        val at = t.y
        t.drag(0.01f)
        assertEquals(at, t.y, 0.1f)
        t.drag(10f)
        assertTrue(t.y > at)
    }

    @Test
    fun olderLinesTakeOverWhatWasPulled() {
        val t = Text(history = 5, offset = 5)
        t.drag(150f)
        val at = t.y
        t.history = 50
        t.offset += t.travel.adopt(LINE, t.history - t.offset)
        assertEquals(at, t.y, 0.1f)
        assertEquals(0f, t.travel.pull, 0f)
        t.drag(25f)
        assertEquals(at + 25, t.y, 0.1f)
    }
}
