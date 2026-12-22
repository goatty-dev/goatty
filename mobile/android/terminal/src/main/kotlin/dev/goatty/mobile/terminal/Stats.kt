package dev.goatty.mobile.terminal

import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import java.util.Locale

/** How long things take, for the overlay and for measuring on a phone. */
class Stats(density: Float) {
    private class Window(private val size: Int = 240) {
        private val values = LongArray(size)
        private var n = 0

        fun add(v: Long) {
            values[n++ % size] = v
        }

        fun clear() {
            n = 0
        }

        val count get() = minOf(n, size)

        fun percentile(p: Int): Float {
            if (count == 0) return 0f
            val sorted = values.copyOf(count).apply { sort() }
            return sorted[((count - 1) * p / 100)] / 1e6f
        }
    }

    private val pulls = Window()
    private val draws = Window()
    private val echoes = Window()
    private var typedAt = 0L
    private var rows = 0
    private var frames = 0L

    /** Between frames that follow each other. */
    private val gaps = Window()
    private var lastDraw = 0L

    fun pulled(nanos: Long, fresh: Int) {
        pulls.add(nanos)
        rows = fresh
        if (typedAt != 0L && fresh > 0) {
            echoes.add(System.nanoTime() - typedAt)
            typedAt = 0
        }
    }

    fun drawn(nanos: Long) {
        draws.add(nanos)
        frames++
        val now = System.nanoTime()
        if (now - lastDraw < 100_000_000L) gaps.add(now - lastDraw)
        lastDraw = now
    }

    fun typed() {
        if (typedAt == 0L) typedAt = System.nanoTime()
    }

    fun summary(): String = String.format(
        Locale.ROOT, "frames %d  pull %.2f/%.2f ms  draw %.2f/%.2f ms  gap %.1f/%.1f ms  key to frame %.0f/%.0f ms  rows %d",
        frames, pulls.percentile(50), pulls.percentile(95), draws.percentile(50), draws.percentile(95),
        gaps.percentile(50), gaps.percentile(95), echoes.percentile(50), echoes.percentile(95), rows,
    )

    fun clear() {
        listOf(pulls, draws, echoes, gaps).forEach { it.clear() }
        frames = 0
    }

    private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textSize = 11 * density
        color = Color.WHITE
        setShadowLayer(3 * density, 0f, 0f, Color.BLACK)
    }

    private val back = Paint().apply { color = 0xc0000000.toInt() }

    fun draw(canvas: Canvas, m: Metrics, width: Int) {
        val line = paint.fontSpacing
        val all = summary().split("  ").plus("cell ${m.cellWidth}x${m.cellHeight}")
        canvas.drawRect(width - all.maxOf(paint::measureText) - 16, 0f, width.toFloat(), line * (all.size + 0.4f), back)
        all.forEachIndexed { i, s ->
            canvas.drawText(s, width - paint.measureText(s) - 8, line * (i + 1), paint)
        }
    }
}
