package dev.goatty.mobile.ui.terminal

import android.animation.ValueAnimator
import androidx.compose.animation.core.AnimationSpec
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animate
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlin.math.abs
import kotlin.math.sign
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** What fills the stage: a tab, and which of its panes where only one of them has room. */
data class Page(val tab: ULong, val pane: ULong? = null)

/**
 * Tabs lie next to each other: a finger pulls the next one in, and any other
 * way to another tab goes the same way. The core hears of it as soon as the
 * finger is up. Until it answers, and until everything rests, a still picture
 * stands for whichever of the two pages isn't the live one.
 */
class Pager {
    /** The page that's there when all is at rest, and how far it's from its place. */
    var front by mutableStateOf<Page?>(null)
        private set
    var at by mutableFloatStateOf(0f)
        private set

    /** The other one in sight, to the right of [front] (1) or to the left (-1). */
    var beside by mutableStateOf<Page?>(null)
        private set
    var side by mutableIntStateOf(1)
        private set

    /** The one the core shows. */
    private var live by mutableStateOf<Page?>(null)

    /** From one page to the next, with the gap between them. */
    var span = 1f

    /** The furthest a page moves when there's none next to it. */
    var give = 1f

    /** A finger faster than this turns the page, however short its way. */
    var fast = 1f
    var scope: CoroutineScope? = null

    private var held = false
    private var from = 0f
    private var motion: Job? = null

    /** How far a page is from its place, in pixels. */
    fun offsetOf(page: Page) = if (page == beside && page != front) at + side * span else at

    /** 0: only [front] is in sight, 1: only [beside]. */
    val part get() = if (beside == null) 0f else (abs(at) / span).coerceIn(0f, 1f)

    /** Pages in sight that aren't live. */
    val still get() = listOfNotNull(front, beside).filter { it != live }

    // ---- a finger ----

    /** Pulled [dx] pixels from where it was. [next]: the page that way (1 or -1). */
    fun drag(dx: Float, next: (Page, Int) -> Page?) {
        val page = front ?: return
        if (!held) {
            held = true
            motion?.cancel()
            from = at
        }
        val to = from + dx
        val way = if (to < 0) 1 else -1
        if (to != 0f && (beside == null || side != way)) {
            beside = next(page, way)
            side = way
        }
        at = if (beside != null) to.coerceIn(-span, span) else soft(to)
    }

    /** Let go with [velocity]; null: it's not a swipe after all. Returns the page to go to. */
    fun release(velocity: Float?): Page? {
        if (!held) return null
        held = false
        val other = beside
        val turns = other != null && velocity != null && turns(at, velocity)
        if (turns) {
            beside = front
            front = other
            at += side * span
            side = -side
        }
        move(spring(1f, 420f, 0.5f), velocity ?: 0f)
        return other.takeIf { turns }
    }

    /** Far enough, or fast enough, and not on the way back. */
    private fun turns(at: Float, velocity: Float): Boolean {
        val there = velocity * at.sign
        return there > fast || abs(at) > span * 0.4f && there > -fast
    }

    /** Less and less, for a page with none next to it. */
    private fun soft(to: Float) = to.sign * give * (1 - 1 / (abs(to) * 0.5f / give + 1))

    // ---- every other way ----

    /**
     * The core shows [page] now. [order] is each page's place in the row, null
     * for one that's gone.
     */
    fun show(page: Page, order: (Page) -> Int?) {
        if (page == live) return
        live = page
        // The one the finger went to.
        if (page == front) return
        val old = front
        val (a, b) = old?.let(order) to order(page)
        front = page
        motion?.cancel()
        held = false
        // The same tab with or without its other panes isn't another page.
        val same = old != null && old.tab == page.tab && (old.pane == null || page.pane == null)
        if (a == null || b == null || a == b || same || !ValueAnimator.areAnimatorsEnabled()) return rest()
        beside = old
        side = if (b > a) -1 else 1
        at = -side * span
        move(tween(240, easing = FastOutSlowInEasing))
    }

    private fun rest() {
        at = 0f
        beside = null
    }

    private fun move(how: AnimationSpec<Float>, velocity: Float = 0f) {
        motion?.cancel()
        val start = at
        motion = scope?.launch {
            // Never past its place: there may be nothing on that side.
            if (start != 0f) animate(start, 0f, velocity, how) { value, _ -> at = if (value.sign == start.sign) value else 0f }
            at = 0f
            // The live terminal takes its place before the picture goes.
            var waited = 0
            while (live != front && waited < PATIENCE) {
                delay(16)
                waited += 16
            }
            if (live != front) front = live
            beside = null
        } ?: return rest()
    }

    private companion object {
        const val PATIENCE = 2_000
    }
}
