package dev.goatty.mobile.terminal

import android.content.res.AssetManager
import android.graphics.Paint
import android.graphics.Typeface
import android.graphics.fonts.Font
import android.graphics.fonts.FontFamily
import android.graphics.fonts.FontStyle
import java.io.File
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.roundToInt

/** The terminal's typefaces: regular, bold, italic, bold italic. */
class FontSet(private val faces: List<Typeface>) {
    fun face(style: Int): Typeface = faces[style and (DisplayList.BOLD or DisplayList.ITALIC)]

    companion object {
        /**
         * [main] with goatty's bundled font behind it, so icons work with any
         * font, then [fallbacks], then the phone's own fonts (emoji, CJK).
         */
        fun load(assets: AssetManager, main: File?, fallbacks: List<File>): FontSet {
            val bundled = bundled(assets)
            val families = buildList {
                main?.let { family(it) }?.let(::add)
                fallbacks.mapNotNullTo(this) { family(it) }
                add(bundled)
            }
            return FontSet(List(4) { style ->
                val wanted = FontStyle(
                    if (style and DisplayList.BOLD != 0) FontStyle.FONT_WEIGHT_BOLD else FontStyle.FONT_WEIGHT_NORMAL,
                    if (style and DisplayList.ITALIC != 0) FontStyle.FONT_SLANT_ITALIC else FontStyle.FONT_SLANT_UPRIGHT,
                )
                val builder = Typeface.CustomFallbackBuilder(families[0])
                families.drop(1).take(Typeface.CustomFallbackBuilder.getMaxCustomFallbackCount() - 1).forEach(builder::addCustomFallback)
                builder.setStyle(wanted).setSystemFallback("monospace").build()
            })
        }

        private fun bundled(assets: AssetManager): FontFamily {
            val font = { name: String -> Font.Builder(assets, "fonts/JetBrainsMonoNerdFont-$name.ttf").build() }
            return FontFamily.Builder(font("Regular")).addFont(font("Bold")).addFont(font("Italic")).addFont(font("BoldItalic")).build()
        }

        private fun family(file: File): FontFamily? =
            runCatching { FontFamily.Builder(Font.Builder(file).build()).build() }.getOrNull()

        /** Whether every character is equally wide, as a terminal needs. */
        fun isMonospaced(face: Typeface): Boolean {
            val paint = Paint().apply {
                typeface = face
                textSize = 100f
            }
            val width = widthOf(paint, "0")
            return width > 0 && isEven(paint, width, 0.5f)
        }

        internal fun isEven(paint: Paint, width: Float, off: Float): Boolean =
            (' '..'~').all { abs(widthOf(paint, it.toString()) - width) <= off }

        /** The exact width. `Paint.measureText` rounds it up to whole pixels, which adds up over a line. */
        fun widthOf(paint: Paint, text: String): Float =
            paint.getRunAdvance(text, 0, text.length, 0, text.length, false, text.length)
    }
}

/** A font at a size, and the grid it makes. */
class Metrics(val fonts: FontSet, val textSize: Float, lineHeight: Float, val ligatures: Boolean) {
    private val paints = Array(4) { style ->
        Paint(Paint.ANTI_ALIAS_FLAG or Paint.SUBPIXEL_TEXT_FLAG).apply {
            typeface = fonts.face(style)
            textSize = this@Metrics.textSize
            hinting = Paint.HINTING_OFF
            isLinearText = true
            fontFeatureSettings = if (ligatures) null else "'liga' 0, 'clig' 0, 'calt' 0"
        }
    }

    /** Whole pixels, so backgrounds and lines meet without seams. */
    val cellWidth: Int = max(1, FontSet.widthOf(paints[0], "0").roundToInt())
    val cellHeight: Int
    val baseline: Float
    val underline: Float
    val stroke: Float = max(1f, (textSize / 14f).roundToInt().toFloat())

    init {
        val m = paints[0].fontMetrics
        // The desktop's grid. A tight one may let accents touch the line above.
        cellHeight = max(1, (textSize * lineHeight).roundToInt())
        baseline = ((cellHeight - (m.descent - m.ascent)) / 2 - m.ascent).roundToInt().toFloat()
        underline = (baseline + max(stroke, m.descent * 0.45f)).coerceAtMost(cellHeight - stroke)
        for (p in paints) {
            // The glyphs are stretched by the fraction the grid is off: a run of them has to end where its cells do.
            // Android rounds each glyph's width to parts of a pixel, so the first try may still be a little off.
            for (attempt in 0 until 5) {
                val advance = FontSet.widthOf(p, "0")
                if (advance <= 0f || advance == cellWidth.toFloat()) break
                p.textScaleX *= cellWidth / advance
            }
        }
    }

    private val even = BooleanArray(4) { FontSet.isEven(paints[it], cellWidth.toFloat(), 0.006f) }

    /** Whether every letter fills its cell exactly, so that many can be drawn in one go. */
    fun even(style: Int): Boolean = even[style and (DisplayList.BOLD or DisplayList.ITALIC)]

    fun paint(style: Int): Paint = paints[style and (DisplayList.BOLD or DisplayList.ITALIC)]
}
