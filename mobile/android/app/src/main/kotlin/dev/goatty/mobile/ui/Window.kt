package dev.goatty.mobile.ui

import androidx.activity.compose.LocalActivity
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntRect
import androidx.compose.ui.unit.dp
import androidx.window.layout.FoldingFeature
import androidx.window.layout.WindowInfoTracker
import kotlinx.coroutines.flow.catch

/**
 * What the app has room for. It follows the window, never the device: a
 * tablet in split screen is a phone (docs/architecture.md, "Every screen").
 */
enum class WindowKind {
    /** A phone: one page, one pane, places at the bottom. */
    COMPACT,

    /** A phone on its side: height is what's missing. */
    LOW,

    /** A tablet upright, an open foldable: splits, places at the side. */
    MEDIUM,

    /** A tablet on its side, a desktop window: list and page next to each other. */
    EXPANDED,
}

/** The fold of the window, in its pixels. */
data class Hinge(
    val bounds: IntRect,
    /** From top to bottom: the window has a left and a right half. */
    val upright: Boolean,
    /** Stands half open, like a laptop or a book. */
    val halfOpen: Boolean,
)

data class Window(val width: Dp, val height: Dp, /** Only one that content must keep clear of. */ val hinge: Hinge? = null) {
    val kind = when {
        height < 480.dp -> WindowKind.LOW
        width < 600.dp -> WindowKind.COMPACT
        width < 840.dp -> WindowKind.MEDIUM
        else -> WindowKind.EXPANDED
    }

    /** Room for more than a phone's screen. */
    val wide get() = kind == WindowKind.MEDIUM || kind == WindowKind.EXPANDED
    val low get() = kind == WindowKind.LOW
}

val LocalWindow = staticCompositionLocalOf { Window(411.dp, 891.dp) }

/** The app's window now. */
@Composable
fun currentWindow(): Window {
    val size = LocalWindowInfo.current.containerSize
    val activity = LocalActivity.current
    val hinge by produceState<Hinge?>(null, activity) {
        if (activity == null) return@produceState
        WindowInfoTracker.getOrCreate(activity).windowLayoutInfo(activity).catch { }.collect { info ->
            value = info.displayFeatures.filterIsInstance<FoldingFeature>().firstOrNull { it.isSeparating }?.let {
                val b = it.bounds
                Hinge(IntRect(b.left, b.top, b.right, b.bottom), it.orientation == FoldingFeature.Orientation.VERTICAL, it.state == FoldingFeature.State.HALF_OPENED)
            }
        }
    }
    return with(LocalDensity.current) { Window(size.width.toDp(), size.height.toDp(), hinge) }
}
