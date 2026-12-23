package dev.goatty.mobile.ui.terminal

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.os.Build
import dev.goatty.mobile.core.Core
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import java.io.ByteArrayOutputStream

private const val NAME = "last-screen"

/** A picture of the terminal, encrypted, for the moment before the next start is connected. */
fun keepLastScreen(core: Core, terminal: TerminalState) {
    val views = terminal.surfaces.mapNotNull { it.view }.filter { it.isAttachedToWindow && it.width > 0 && it.height > 0 }
    if (views.isEmpty()) return
    val at = IntArray(2)
    val spots = views.map { v ->
        v.getLocationInWindow(at)
        at[0] to at[1]
    }
    val (left, top) = spots.minOf { it.first } to spots.minOf { it.second }
    val (right, bottom) = views.indices.maxOf { spots[it].first + views[it].width } to views.indices.maxOf { spots[it].second + views[it].height }
    val picture = runCatching {
        Bitmap.createBitmap(right - left, bottom - top, Bitmap.Config.ARGB_8888).also { b ->
            val canvas = Canvas(b)
            views.forEachIndexed { i, v ->
                canvas.save()
                canvas.translate((spots[i].first - left).toFloat(), (spots[i].second - top).toFloat())
                v.draw(canvas)
                canvas.restore()
            }
        }
    }.getOrNull() ?: return
    core.scope.launch(Dispatchers.IO) {
        val out = ByteArrayOutputStream()
        @Suppress("DEPRECATION")
        picture.compress(if (Build.VERSION.SDK_INT >= 30) Bitmap.CompressFormat.WEBP_LOSSLESS else Bitmap.CompressFormat.PNG, 60, out)
        picture.recycle()
        runCatching { core.vault.put(NAME, out.toByteArray()) }
    }
}

fun forgetLastScreen(core: Core) {
    core.scope.launch(Dispatchers.IO) { runCatching { core.vault.delete(NAME) } }
}

/** Reads from the disk. */
fun lastScreen(core: Core): Bitmap? = runCatching { core.vault.get(NAME)?.let { BitmapFactory.decodeByteArray(it, 0, it.size) } }.getOrNull()
