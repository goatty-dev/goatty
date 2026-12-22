package dev.goatty.mobile.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.addPathNodes
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp

private class Mark(val accent: Color, val ear: Color, val head: Color, val edge: Color, val face: Color)

/** goatty's mark in the theme's colors, mixed as on the desktop (`ui/brand.rs`). */
private fun mark(m: Mark): ImageVector = ImageVector.Builder("goatty", 48.dp, 48.dp, 256f, 256f).apply {
    fun line(d: String, color: Color, width: Float) = addPath(
        addPathNodes(d), stroke = SolidColor(color), strokeLineWidth = width, strokeLineCap = StrokeCap.Round, strokeLineJoin = StrokeJoin.Round,
    )
    fun area(d: String, color: Color) = addPath(addPathNodes(d), fill = SolidColor(color))
    line("M88 83C66 80 53 65 58 49C62 35 79 31 88 41C92 45 91 51 87 55", m.accent, 17f)
    line("M168 83C190 80 203 65 198 49C194 35 177 31 168 41C164 45 165 51 169 55", m.accent, 17f)
    area("M61 106C49 97 32 95 20 99C13 101 17 110 23 117C33 130 46 136 61 129V106Z", m.accent)
    area("M29 107C38 106 48 110 54 117C43 118 35 114 29 107Z", m.ear)
    area("M195 106C207 97 224 95 236 99C243 101 239 110 233 117C223 130 210 136 195 129V106Z", m.accent)
    area("M227 107C218 106 208 110 202 117C213 118 221 114 227 107Z", m.ear)
    area("M113 201H143C142 215 137 224 128 230C119 224 114 215 113 201Z", m.accent)
    val head = "M90 73H166C189.196 73 208 91.804 208 115V167C208 190.196 189.196 209 166 209H90C66.804 209 48 190.196 48 167V115C48 91.804 66.804 73 90 73Z"
    area(head, m.head)
    line(head, m.edge, 6f)
    line("M83 109L106 130L83 151", m.face, 13f)
    line("M146 133H174", m.face, 13f)
    line("M115 188.5H143C145.167 188 149.7 186 150.5 182", m.face, 8f)
}.build()

@Composable
fun Logo(size: Dp, modifier: Modifier = Modifier) {
    val c = goatty
    val image = remember(c) {
        val (bg, fg) = c.bg.c to c.text.c
        // On light themes the head stays a dark terminal.
        val head = if (c.dark) lerp(bg, fg, 0.04f) else lerp(Color.Black, fg, (0.16f / fg.luminance().coerceAtLeast(0.01f)).coerceAtMost(0.75f))
        mark(Mark(c.accent.c, lerp(c.accent.c, Color.Black, 0.44f), head, lerp(head, if (c.dark) fg else bg, 0.16f), if (c.dark) fg else bg))
    }
    Image(image, null, modifier.size(size))
}

/** The name as it's written: in the terminal's font. The color is the mark's job. */
@Composable
fun Wordmark(size: Int = 24, modifier: Modifier = Modifier) {
    Text(
        "goatty",
        modifier.clearAndSetSemantics {
            contentDescription = "goatty"
            heading()
        },
        goatty.text.c, fontSize = size.sp, fontFamily = Mono, fontWeight = FontWeight.Bold, letterSpacing = (-0.06).em, maxLines = 1, softWrap = false,
    )
}

/** Mark and name, for the top of the first screen. */
@Composable
fun Brand(modifier: Modifier = Modifier) {
    Row(modifier, Arrangement.spacedBy(10.dp), Alignment.CenterVertically) {
        Logo(36.dp)
        Wordmark()
    }
}
