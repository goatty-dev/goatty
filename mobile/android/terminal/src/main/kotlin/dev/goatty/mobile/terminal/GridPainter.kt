package dev.goatty.mobile.terminal

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Rect
import android.graphics.RectF
import android.graphics.RenderNode
import android.util.LruCache
import dev.goatty.mobile.core.Native
import java.nio.ByteBuffer

/**
 * Draws display lists. Each row is recorded once into a [RenderNode] and
 * found again by its hash, so scrolling and typing only record new rows.
 */
class GridPainter(
    private val loadImage: (id: Long, into: ByteBuffer) -> Boolean,
    private val loadShape: (character: Int, width: Float, height: Float, textSize: Float) -> FloatArray = Native::shape,
) {
    var metrics: Metrics? = null
        set(value) {
            if (field === value) return
            field = value
            shapes.clear()
            rows.values.forEach { it.recorded = false }
        }

    private class Row {
        /** The row's words, with text positions into [text]. */
        var words = IntArray(0)
        var text = CharArray(0)
        val nodes = arrayOf(RenderNode("background"), RenderNode("text"))
        var recorded = false
        var hasBackground = false
        var frame = 0
    }

    private class Shape(val rects: FloatArray, val paths: List<Pair<Path, Float>>)

    private val rows = HashMap<Long, Row>()
    private val spare = ArrayDeque<Row>()
    private var order = arrayOfNulls<Row>(0)
    private var count = 0
    private var frame = 0

    private val shapes = HashMap<Int, Shape>()
    private val images = object : LruCache<Long, Bitmap>(IMAGE_BYTES) {
        override fun sizeOf(key: Long, value: Bitmap) = value.allocationByteCount
    }

    private val fill = Paint()
    private val shapePaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val imagePaint = Paint(Paint.FILTER_BITMAP_FLAG)
    private val source = Rect()
    private val target = RectF()
    private val wave = Path()

    /** Rows recorded for the last frame. */
    var fresh = 0
        private set

    /** The next [take] comes from another pane: keep nothing. */
    fun forget() {
        rows.values.forEach(::recycle)
        rows.clear()
        count = 0
        images.evictAll()
    }

    private fun recycle(row: Row) {
        if (spare.size < MAX_SPARE) spare.addLast(row) else row.nodes.forEach { it.discardDisplayList() }
    }

    /** Take over the rows of a new frame. */
    fun take(list: DisplayList) {
        frame++
        fresh = 0
        count = list.tableRows
        if (order.size < count) order = arrayOfNulls(count)
        for (i in 0 until count) {
            val hash = list.rowHash(i)
            var row = rows[hash]
            val at = list.rowContents(i)
            if (at != 0) {
                row = row ?: (spare.removeLastOrNull() ?: Row()).also { rows[hash] = it }
                copy(list, at, row)
                row.recorded = false
                fresh++
            }
            row?.frame = frame
            order[i] = row
        }
        val old = rows.values.iterator()
        while (old.hasNext()) {
            val row = old.next()
            if (row.frame != frame) {
                old.remove()
                recycle(row)
            }
        }
    }

    private fun copy(list: DisplayList, at: Int, row: Row) {
        val w = list.words
        val (backgrounds, runs, shapes) = Triple(w[at], w[at + 1], w[at + 2])
        val size = 3 + backgrounds * 3 + runs * 6 + shapes * 3
        row.words = w.copyOfRange(at, at + size)
        var from = Int.MAX_VALUE
        var to = 0
        for (r in 0 until runs) {
            val p = 3 + backgrounds * 3 + r * 6
            from = minOf(from, row.words[p + 4])
            to = maxOf(to, row.words[p + 4] + row.words[p + 5])
        }
        row.text = if (to > from) list.text.copyOfRange(from, to) else CharArray(0)
        for (r in 0 until runs) row.words[3 + backgrounds * 3 + r * 6 + 4] -= from
        row.hasBackground = backgrounds > 0
    }

    /**
     * Draws the frame with the first row of its viewport at the origin, plus
     * the rows above it.
     */
    fun draw(canvas: Canvas, list: DisplayList) {
        val m = metrics ?: return
        drawImages(canvas, list, m, BELOW_BACKGROUND)
        eachRow(canvas, list, m, BACKGROUNDS)
        drawImages(canvas, list, m, BELOW_TEXT)
        eachRow(canvas, list, m, TEXT)
        drawImages(canvas, list, m, ABOVE_TEXT)
    }

    private fun eachRow(canvas: Canvas, list: DisplayList, m: Metrics, part: Int) {
        val width = list.cols * m.cellWidth
        for (i in 0 until count) {
            val row = order[i] ?: continue
            if (part == BACKGROUNDS && !row.hasBackground) continue
            canvas.save()
            canvas.translate(0f, ((i - list.above) * m.cellHeight).toFloat())
            if (canvas.isHardwareAccelerated) {
                if (!row.recorded || !row.nodes[TEXT].hasDisplayList()) record(row, width, m)
                canvas.drawRenderNode(row.nodes[part])
            } else {
                paint(canvas, row, m, part)
            }
            canvas.restore()
        }
    }

    private fun record(row: Row, width: Int, m: Metrics) {
        for (part in 0..1) {
            if (part == BACKGROUNDS && !row.hasBackground) continue
            val node = row.nodes[part]
            node.setPosition(0, 0, width, m.cellHeight)
            // Accents and tall icons may reach into the lines around.
            node.setClipToBounds(false)
            val canvas = node.beginRecording(width, m.cellHeight)
            try {
                paint(canvas, row, m, part)
            } finally {
                node.endRecording()
            }
        }
        row.recorded = true
    }

    private fun paint(canvas: Canvas, row: Row, m: Metrics, part: Int) {
        val w = row.words
        val cell = m.cellWidth.toFloat()
        var p = 3
        if (part == BACKGROUNDS) {
            repeat(w[0]) {
                fill.color = w[p + 2]
                canvas.drawRect(w[p] * cell, 0f, w[p + 1] * cell, m.cellHeight.toFloat(), fill)
                p += 3
            }
            return
        }
        p += w[0] * 3
        repeat(w[1]) {
            run(canvas, m, w[p] * cell, w[p + 1], w[p + 2], w[p + 3], row.text, w[p + 4], w[p + 5])
            p += 6
        }
        repeat(w[2]) {
            shape(canvas, m, w[p] * cell, w[p + 1], w[p + 2])
            p += 3
        }
    }

    /** Text of [cells] cells in one look, its first cell at [x]. */
    fun run(canvas: Canvas, m: Metrics, x: Float, cells: Int, color: Int, style: Int, text: CharArray, start: Int, length: Int) {
        val paint = m.paint(style)
        paint.color = color
        val width = (cells * m.cellWidth).toFloat()
        if (length > 0) {
            if (style and DisplayList.ASCII != 0) {
                if (m.even(style)) {
                    canvas.drawTextRun(text, start, length, start, length, x, m.baseline, false, paint)
                } else {
                    // A font that isn't made for terminals: each letter goes into the middle of its own cell.
                    val cell = m.cellWidth.toFloat()
                    for (i in 0 until length) glyph(canvas, m, x + i * cell, cell, paint, text, start + i, 1, centered = true)
                }
            } else {
                glyph(canvas, m, x, width, paint, text, start, length)
            }
        }
        if (style and (DisplayList.UNDERLINE or DisplayList.UNDERCURL or DisplayList.STRIKE) != 0) decorate(canvas, m, x, width, color, style)
    }

    /** One character, which may come from another font: it must fit its cells. */
    private fun glyph(canvas: Canvas, m: Metrics, x: Float, width: Float, paint: Paint, text: CharArray, start: Int, length: Int, centered: Boolean = false) {
        val advance = paint.getRunAdvance(text, start, start + length, start, start + length, false, start + length)
        if (advance <= width + 0.5f) {
            // A narrower wide character sits in the middle of its two cells.
            val pad = if (centered || width > m.cellWidth) (width - advance) / 2 else 0f
            canvas.drawTextRun(text, start, length, start, length, x + pad, m.baseline, false, paint)
            return
        }
        val scale = width / advance
        canvas.save()
        canvas.translate(x, m.cellHeight / 2f)
        canvas.scale(scale, scale)
        canvas.drawTextRun(text, start, length, start, length, 0f, m.baseline - m.cellHeight / 2f, false, paint)
        canvas.restore()
    }

    private fun decorate(canvas: Canvas, m: Metrics, x: Float, width: Float, color: Int, style: Int) {
        fill.color = color
        if (style and DisplayList.UNDERLINE != 0) canvas.drawRect(x, m.underline, x + width, m.underline + m.stroke, fill)
        if (style and DisplayList.STRIKE != 0) {
            val y = (m.baseline * 0.7f).toInt().toFloat()
            canvas.drawRect(x, y, x + width, y + m.stroke, fill)
        }
        if (style and DisplayList.UNDERCURL != 0) {
            val half = m.cellWidth / 2f
            val high = (m.cellHeight - m.underline - m.stroke).coerceIn(m.stroke, m.stroke * 2)
            wave.rewind()
            wave.moveTo(x, m.underline + high / 2)
            var at = x
            var up = true
            while (at < x + width - 0.5f) {
                wave.quadTo(at + half / 2, m.underline + if (up) -high / 2 else high * 1.5f, at + half, m.underline + high / 2)
                at += half
                up = !up
            }
            shapePaint.style = Paint.Style.STROKE
            shapePaint.strokeWidth = m.stroke
            shapePaint.color = color
            canvas.drawPath(wave, shapePaint)
        }
    }

    /** A line, block or Powerline character, as geometry. */
    private fun shape(canvas: Canvas, m: Metrics, x: Float, character: Int, color: Int) {
        val shape = shapes.getOrPut(character) { parse(loadShape(character, m.cellWidth.toFloat(), m.cellHeight.toFloat(), m.textSize)) }
        val r = shape.rects
        for (i in r.indices step 5) {
            fill.color = if (r[i + 4] >= 1f) color else fade(color, r[i + 4])
            canvas.drawRect(x + r[i], r[i + 1], x + r[i + 2], r[i + 3], fill)
        }
        if (shape.paths.isEmpty()) return
        canvas.save()
        canvas.translate(x, 0f)
        canvas.clipRect(0, 0, m.cellWidth, m.cellHeight)
        shapePaint.color = color
        for ((path, stroke) in shape.paths) {
            shapePaint.style = if (stroke < 0) Paint.Style.FILL else Paint.Style.STROKE
            shapePaint.strokeWidth = stroke
            canvas.drawPath(path, shapePaint)
        }
        canvas.restore()
    }

    private fun parse(d: FloatArray): Shape {
        if (d.isEmpty()) return Shape(d, emptyList())
        val rects = d[0].toInt() * 5
        var p = 1 + rects
        val paths = List(d[p++].toInt()) {
            val stroke = d[p++]
            val path = Path()
            repeat(d[p++].toInt()) {
                when (d[p++].toInt()) {
                    0 -> path.moveTo(d[p++], d[p++])
                    1 -> path.lineTo(d[p++], d[p++])
                    2 -> path.cubicTo(d[p++], d[p++], d[p++], d[p++], d[p++], d[p++])
                    else -> path.close()
                }
            }
            path to stroke
        }
        return Shape(d.copyOfRange(1, 1 + rects), paths)
    }

    private fun drawImages(canvas: Canvas, list: DisplayList, m: Metrics, layer: Int) {
        for (i in 0 until list.imageCount) {
            val w = list.words
            val p = list.image(i)
            if (w[p + 10] != layer) continue
            val id = (w[p].toLong() and 0xffffffffL) or (w[p + 1].toLong() shl 32)
            val bitmap = images[id] ?: load(id, w[p + 11], w[p + 12]) ?: continue
            val f = { n: Int -> Float.fromBits(w[p + n]) }
            target.left = f(2) * m.cellWidth
            target.top = f(3) * m.cellHeight
            target.right = target.left + f(4) * m.cellWidth
            target.bottom = target.top + f(5) * m.cellHeight
            source.set(
                (f(6) * bitmap.width).toInt(), (f(7) * bitmap.height).toInt(),
                Math.round(f(8) * bitmap.width), Math.round(f(9) * bitmap.height),
            )
            canvas.drawBitmap(bitmap, source, target, imagePaint)
        }
    }

    private fun load(id: Long, width: Int, height: Int): Bitmap? {
        val bytes = width.toLong() * height * 4
        if (width <= 0 || height <= 0 || bytes > IMAGE_BYTES) return null
        val pixels = ByteBuffer.allocateDirect(bytes.toInt())
        if (!loadImage(id, pixels)) return null
        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        bitmap.copyPixelsFromBuffer(pixels)
        images.put(id, bitmap)
        return bitmap
    }

    fun trim() {
        images.evictAll()
        spare.clear()
    }

    companion object {
        private const val BACKGROUNDS = 0
        private const val TEXT = 1
        private const val BELOW_BACKGROUND = 0
        private const val BELOW_TEXT = 1
        private const val ABOVE_TEXT = 2
        private const val MAX_SPARE = 80
        private const val IMAGE_BYTES = 96 shl 20

        fun fade(color: Int, alpha: Float) = Color.argb((Color.alpha(color) * alpha).toInt(), Color.red(color), Color.green(color), Color.blue(color))
    }
}
