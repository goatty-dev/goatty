package dev.goatty.mobile.ui

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first

/** Which setting the search leads to: its page shows it, and it lights up. */
class Aim {
    var at by mutableStateOf<String?>(null)
}

val LocalAim = staticCompositionLocalOf { Aim() }

/** A row the search can lead to. */
@Composable
fun Aimed(title: String, content: @Composable () -> Unit) {
    val aim = LocalAim.current
    val row = remember { BringIntoViewRequester() }
    val glow = remember { Animatable(0f) }
    var size by remember { mutableStateOf(IntSize.Zero) }
    // With some of what's around it, not at the very edge.
    val around = with(LocalDensity.current) { 200.dp.toPx() }
    if (aim.at == title) LaunchedEffect(Unit) {
        val now = snapshotFlow { size }.first { it.height > 0 }
        withFrameNanos { }
        row.bringIntoView(Rect(0f, -around, now.width.toFloat(), now.height + around))
        glow.animateTo(1f, tween(250))
        delay(600)
        glow.animateTo(0f, tween(900))
        aim.at = null
    }
    val light = goatty.accent.c
    Box(
        Modifier.bringIntoViewRequester(row).onSizeChanged { size = it }.drawWithContent {
            drawContent()
            if (glow.value > 0f) drawRect(light, alpha = glow.value * 0.25f)
        },
    ) { content() }
}
