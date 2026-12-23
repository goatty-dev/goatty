package dev.goatty.mobile.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import java.text.BreakIterator

/** One or two letters that stand for a name: the first of its first two words. */
fun monogram(name: String): String {
    val words = name.split(Regex("[^\\p{L}\\p{N}\\p{So}\\p{M}\\u200d\\ufe0f]+")).filter { it.isNotEmpty() }
    val first = words.firstOrNull()?.let(::firstSign) ?: return "?"
    // An emoji is a sign of its own.
    if (!first.first().isLetterOrDigit()) return first
    val second = words.getOrNull(1)?.let(::firstSign)?.takeIf { it.first().isLetterOrDigit() }.orEmpty()
    return (first + second).uppercase()
}

/** What a reader takes for one character. */
private fun firstSign(word: String): String {
    val signs = BreakIterator.getCharacterInstance().apply { setText(word) }
    signs.first()
    return word.substring(0, signs.next())
}

/** Of the terminal's colors those that don't look like trouble, and three between two of them: with few colors, two workspaces too often get the same. */
private val HUES = listOf(4 to 4, 5 to 5, 6 to 6, 2 to 2, 3 to 3, 4 to 5, 5 to 3, 2 to 3)

/** Which of [HUES] a workspace has, always the same one. */
internal fun hueOf(uid: String): Int = Math.floorMod(uid.fold(7) { h, c -> h * 31 + c.code }.let { it xor (it ushr 15) }, HUES.size)

/** What's drawn on a plate in [hue], and the plate. */
@Composable
fun shades(hue: Color): Pair<Color, Color> {
    val dark = goatty.dark
    return lerp(hue, if (dark) Color.White else Color.Black, if (dark) 0.35f else 0.45f) to hue.copy(alpha = if (dark) 0.24f else 0.18f).compositeOver(goatty.card.c)
}

/** A workspace's sign, the same wherever it's shown. */
@Composable
fun Monogram(uid: String, name: String, size: Dp = 44.dp, shape: Shape = RoundedCornerShape(size * 0.3f)) {
    val colors = goatty
    val (one, other) = HUES[hueOf(uid)]
    val (front, back) = shades(lerp(colors.terminal.getOrNull(one)?.c ?: colors.accent.c, colors.terminal.getOrNull(other)?.c ?: colors.accent.c, 0.5f))
    val text = monogram(name)
    Box(Modifier.size(size).background(back, shape).clearAndSetSemantics {}, Alignment.Center) {
        // Part of a drawing: it doesn't grow with the phone's text size, or it wouldn't fit.
        val sp = with(LocalDensity.current) { (size * if (text.length > 1 && text.first().isLetterOrDigit()) 0.36f else 0.44f).toSp() }
        Text(text, color = front, fontSize = sp, lineHeight = sp, fontWeight = FontWeight.SemiBold, maxLines = 1, softWrap = false, style = MaterialTheme.typography.labelLarge)
    }
}
