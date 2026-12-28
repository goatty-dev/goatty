package dev.goatty.mobile.terminal

import kotlin.math.abs
import kotlin.math.exp
import kotlin.math.floor

/**
 * How far the text is moved, in pixels: between two lines, and past the first
 * or the last one. Lines the host still has count only once they're here:
 * there's nothing to show for them, so for a finger they are an end like any
 * other.
 */
class Travel {
    /** The text is this much further down than its lines say. 0 up to a line. */
    var fraction = 0f
        private set

    /** What a finger pulled past an end, all of it. Below 0 at the newest line. */
    private var pulled = 0f

    /** The most the text gives way. */
    var give = 1f
    private var from = 0L
    private var speed = 0f
    private var back = false

    /** Where the text gave way to, at an end. */
    var pull = 0f
        private set

    fun reset() {
        fraction = 0f
        letGo()
    }

    /** Whole lines again, without moving the pull. */
    fun align() {
        fraction = 0f
    }

    private fun letGo() {
        pulled = 0f
        pull = 0f
        speed = 0f
        back = false
    }

    /** Lines to scroll, and the pixels an end was in the way of. */
    class Step(val lines: Int, val rest: Float)

    /**
     * Move the text down by [dy], for older lines. There are [above] lines
     * over the view and [below] under it, each [line] pixels high.
     */
    fun by(dy: Float, line: Float, above: Int, below: Int): Step {
        val want = fraction + dy
        val at = want.coerceIn(-below.coerceAtLeast(0) * line, above.coerceAtLeast(0) * line)
        // A hair below the next line is the next line.
        val lines = floor(at / line + 0.001f).toInt()
        fraction = (at - lines * line).coerceIn(0f, line)
        return Step(lines, want - at)
    }

    // ---- past the end ----

    /** A finger moves by [dy] while the text is past an end. Returns what's left when it's back. */
    fun loosen(dy: Float): Float {
        hold()
        if (pulled == 0f) return dy
        val now = pulled + dy
        if (now != 0f && (now > 0) == (pulled > 0)) {
            pulled = now
            pull = shown(now)
            return 0f
        }
        letGo()
        return now
    }

    /** The finger goes on where the text can't. */
    fun pullOn(by: Float) {
        hold()
        pulled += by
        pull = shown(pulled)
    }

    /** Less and less, up to [give]. */
    private fun shown(raw: Float): Float {
        val x = abs(raw) * SOFT / give
        return (if (raw < 0) -1 else 1) * give * (1 - 1 / (x + 1))
    }

    /** A finger catches the text on its way back. */
    private fun hold() {
        if (!back) return
        val part = (abs(pull) / give).coerceAtMost(0.99f)
        pulled = (if (pull < 0) -1 else 1) * give / SOFT * part / (1 - part)
        back = false
    }

    /** Back to the end, as a spring that doesn't swing. [v]: pixels per second it still has. */
    fun release(now: Long, v: Float = 0f) {
        if (pull == 0f && v == 0f) return letGo()
        pulled = 0f
        back = true
        from = now
        start = pull
        speed = v
    }

    private var start = 0f

    /** Where the spring is at [now]. False once it's there. */
    fun spring(now: Long): Boolean {
        if (!back) return false
        val t = (now - from) / 1000f
        pull = (start + (speed + STIFF * start) * t) * exp(-STIFF * t)
        if (t > 0.05f && abs(pull) < 0.5f) letGo()
        return back
    }

    /** What a fling still has when it gets to an end: enough to notice, never a jump. */
    fun bump(v: Float) = (v * 0.12f).coerceIn(-give * STIFF * 0.8f, give * STIFF * 0.8f)

    /** Older lines arrived: what was pulled out is a way between them now. */
    fun adopt(line: Float, above: Int): Int {
        if (back || pull <= 0f || above <= 0) return 0
        val dy = pull
        letGo()
        return by(dy, line, above, 0).lines
    }

    private companion object {
        /** A finger moves the text by half of its way at first. */
        const val SOFT = 0.5f
        const val STIFF = 22f
    }
}
