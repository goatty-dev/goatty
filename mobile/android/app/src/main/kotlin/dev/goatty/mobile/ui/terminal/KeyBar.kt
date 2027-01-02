package dev.goatty.mobile.ui.terminal

import android.os.SystemClock
import android.view.HapticFeedbackConstants
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.AwaitPointerEventScope
import androidx.compose.ui.input.pointer.PointerInputChange
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntRect
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupPositionProvider
import androidx.compose.ui.window.PopupProperties
import dev.goatty.mobile.R
import dev.goatty.mobile.core.BarKey
import dev.goatty.mobile.core.KeyAction
import dev.goatty.mobile.core.KeyLayout
import dev.goatty.mobile.core.KeyVariant
import dev.goatty.mobile.core.Modifier as ModifierKey
import dev.goatty.mobile.core.ModifierState
import dev.goatty.mobile.core.ModifierStates
import dev.goatty.mobile.core.ProgramRow
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.roundToInt
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** App actions with an icon, and the label that stands for it. */
private val icons = mapOf(
    "paste" to ("Paste" to R.drawable.ic_clipboard_paste),
    "copy" to ("Copy" to R.drawable.ic_copy),
    "toggle_keyboard" to ("Keyboard" to R.drawable.ic_keyboard),
    "snippets" to ("Snippets" to R.drawable.ic_braces),
    "save_command_line" to ("Save command" to R.drawable.ic_bookmark_plus),
    "reload_shells" to ("Reload shells" to R.drawable.ic_refresh),
    "composer" to ("Compose" to R.drawable.ic_pencil),
    "find" to ("Find" to R.drawable.ic_search),
    "view_last_output" to ("Output" to R.drawable.ic_file_text),
    "copy_last_output" to ("Copy output" to R.drawable.ic_copy),
    "previous_prompt" to ("Prev" to R.drawable.ic_chevron_up),
    "next_prompt" to ("Next" to R.drawable.ic_chevron_down),
    "scroll_to_bottom" to ("Bottom" to R.drawable.ic_arrow_down),
    "clear_screen" to ("Clear" to R.drawable.ic_eraser),
    "context_menu" to ("Menu" to R.drawable.ic_ellipsis),
    "list_sessions" to ("Sessions" to R.drawable.ic_list),
)

fun BarKey.icon(): Int? = (action as? KeyAction.App)?.let { icons[it.action] }?.takeIf { label.isBlank() || label == it.first }?.second

/** What a screen reader calls the key. */
fun BarKey.spoken(): String = when (val a = action) {
    KeyAction.Arrows -> "Arrow keys"
    is KeyAction.App -> icons[a.action]?.first ?: label.ifBlank { a.action.replace('_', ' ') }
    is KeyAction.Key -> a.key.replace("ctrl-", "Control ").replace("shift-", "Shift ").replace("alt-", "Alt ")
    is KeyAction.Modifier -> a.modifier.name.lowercase().replaceFirstChar(Char::uppercase)
    is KeyAction.Text -> label.ifBlank { a.text }
}

private fun BarKey.width(): Dp = when {
    action == KeyAction.Arrows -> 92.dp
    icon() != null -> 46.dp
    else -> maxOf(44f, label.length * 9f + 18f).dp
}

@Composable
fun KeyBar(
    layout: KeyLayout,
    program: ProgramRow?,
    modifiers: ModifierStates,
    settings: Settings,
    onKey: (KeyAction, Boolean) -> Unit,
    onModifier: (ModifierKey, Boolean, Boolean) -> Unit,
    keyboard: Boolean = false,
    startOpen: Boolean = false,
    /** App actions that are on, until their key is pressed again. */
    on: Set<String> = emptySet(),
) {
    var more by rememberSaveable { mutableStateOf(startOpen) }
    val hasMore = layout.more.any { it.keys.isNotEmpty() }
    Column(
        Modifier.fillMaxWidth().background(goatty.sidebar.c).padding(vertical = 3.dp)
            .pointerInput(hasMore) {
                var moved = 0f
                detectVerticalDragGestures(onDragStart = { moved = 0f }) { change, by ->
                    change.consume()
                    moved += by
                    if (hasMore && moved < -20.dp.toPx()) more = true
                    if (moved > 20.dp.toPx()) more = false
                }
            },
    ) {
        val rows = buildList {
            if (program != null) add(program.keys)
            if (more) layout.more.forEach { add(it.keys) }
            layout.rows.forEach { add(it.keys) }
        }.filter { it.isNotEmpty() }
        rows.forEachIndexed { i, keys ->
            Row(Modifier.fillMaxWidth().height(settings.keyHeight.dp)) {
                Keys(keys, modifiers, on, settings, onKey, onModifier, Modifier.weight(1f))
                if (hasMore && i == rows.lastIndex) {
                    Box(
                        Modifier.width(34.dp).fillMaxHeight().clickable(role = Role.Button) { more = !more },
                        contentAlignment = Alignment.Center,
                    ) { Glyph(if (more) R.drawable.ic_chevron_down else R.drawable.ic_chevron_up, if (more) "Fewer keys" else "More keys", 16.dp) }
                }
            }
        }
    }
}

@Composable
private fun Keys(
    keys: List<BarKey>,
    modifiers: ModifierStates,
    on: Set<String>,
    settings: Settings,
    onKey: (KeyAction, Boolean) -> Unit,
    onModifier: (ModifierKey, Boolean, Boolean) -> Unit,
    modifier: Modifier,
) {
    BoxWithConstraints(modifier.fillMaxHeight()) {
        val fits = keys.fold(0.dp) { sum, k -> sum + k.width() } <= maxWidth
        Row(if (fits) Modifier.fillMaxWidth() else Modifier.horizontalScroll(rememberScrollState())) {
            for (key in keys) {
                val m = (key.action as? KeyAction.Modifier)?.modifier
                val held = when (m) {
                    ModifierKey.CTRL -> modifiers.ctrl
                    ModifierKey.ALT -> modifiers.alt
                    ModifierKey.SHIFT -> modifiers.shift
                    ModifierKey.LOGO -> modifiers.logo
                    null -> ModifierState.OFF
                }
                val place = (if (fits) Modifier.weight(key.width().value) else Modifier.width(key.width())).fillMaxHeight().padding(horizontal = 2.dp, vertical = 2.dp)
                if (key.action == KeyAction.Arrows) Stick(settings, onKey, place) else Key(key, held, (key.action as? KeyAction.App)?.action in on, settings, onKey, onModifier, place)
            }
        }
    }
}

@Composable
private fun rememberHaptics(on: Boolean): (Int) -> Unit {
    val view = LocalView.current
    return remember(view, on) { { kind -> if (on) view.performHapticFeedback(kind) } }
}

@Composable
private fun Key(
    key: BarKey,
    held: ModifierState,
    on: Boolean,
    settings: Settings,
    onKey: (KeyAction, Boolean) -> Unit,
    onModifier: (ModifierKey, Boolean, Boolean) -> Unit,
    place: Modifier,
) {
    val haptic = rememberHaptics(settings.haptics)
    val send by rememberUpdatedState(onKey)
    val modify by rememberUpdatedState(onModifier)
    var pressed by remember { mutableStateOf(false) }
    var popup by remember { mutableStateOf(false) }
    var hovered by remember { mutableIntStateOf(-1) }
    var left by remember { mutableFloatStateOf(0f) }
    val spot = remember { PopupSpot() }
    val scope = rememberCoroutineScope()
    val repeat = settings.keyRepeatMs.toLong().coerceIn(15, 500)
    val m = (key.action as? KeyAction.Modifier)?.modifier

    Box(
        place.clip(MaterialTheme.shapes.small)
            .background(
                when {
                    held == ModifierState.LOCKED -> goatty.accent.c
                    held == ModifierState.ONCE || on -> goatty.accentSoft.c
                    pressed -> goatty.controlHover.c
                    else -> goatty.control.c
                },
            )
            .then(if (held == ModifierState.ONCE) Modifier.border(1.dp, goatty.accent.c, MaterialTheme.shapes.small) else Modifier)
            .onGloballyPositioned { left = it.positionInWindow().x }
            .semantics(mergeDescendants = true) {
                role = Role.Button
                contentDescription = key.spoken()
                if (on) selected = true
                if (m != null) stateDescription = when (held) {
                    ModifierState.OFF -> "Off"
                    ModifierState.ONCE -> "For the next key"
                    ModifierState.LOCKED -> "Locked"
                }
                onClick {
                    if (m != null) {
                        modify(m, true, false)
                        modify(m, false, false)
                    } else {
                        send(key.action, false)
                    }
                    true
                }
                customActions = key.variants.map { v ->
                    CustomAccessibilityAction(v.label) {
                        send(v.action, false)
                        true
                    }
                }
            }
            .pointerInput(key, repeat) {
                awaitEachGesture {
                    val down = awaitFirstDown()
                    var up: PointerInputChange? = null
                    /** False: the finger moved on, to scroll the row or to open the others. */
                    suspend fun AwaitPointerEventScope.stillHere(ms: Long): Boolean {
                        var over = false
                        withTimeoutOrNull(ms) {
                            up = waitForUpOrCancellation()
                            over = true
                        }
                        return !over || up != null
                    }
                    // Nothing shows or buzzes until it's clear that this isn't scrolling.
                    if (!stillHere(SETTLE)) return@awaitEachGesture
                    pressed = true
                    if (m != null) modify(m, true, false)
                    try {
                        val here = up != null || stillHere(viewConfiguration.longPressTimeoutMillis - SETTLE)
                        when {
                            !here -> if (m != null) modify(m, false, true)
                            up != null -> {
                                haptic(HapticFeedbackConstants.KEYBOARD_TAP)
                                if (m != null) modify(m, false, false) else send(key.action, false)
                            }
                            m != null -> {
                                haptic(HapticFeedbackConstants.LONG_PRESS)
                                // Held like on a real keyboard, for keys pressed meanwhile.
                                hold { }
                                modify(m, false, false)
                            }
                            key.variants.isNotEmpty() -> {
                                haptic(HapticFeedbackConstants.LONG_PRESS)
                                popup = true
                                hovered = -1
                                hold { at ->
                                    if (hypot(at.x - down.position.x, at.y - down.position.y) > viewConfiguration.touchSlop) {
                                        val now = spot.cell(left + at.x, key.variants.size)
                                        if (now != hovered) haptic(HapticFeedbackConstants.CLOCK_TICK)
                                        hovered = now
                                    }
                                }
                                key.variants.getOrNull(hovered)?.let {
                                    popup = false
                                    send(it.action, false)
                                }
                            }
                            key.action is KeyAction.Key -> {
                                haptic(HapticFeedbackConstants.KEYBOARD_TAP)
                                send(key.action, false)
                                repeating({ repeat }) { send(key.action, true) }
                            }
                            else -> {
                                hold { }
                                haptic(HapticFeedbackConstants.KEYBOARD_TAP)
                                send(key.action, false)
                            }
                        }
                    } finally {
                        // A quick tap is over before it was ever drawn.
                        if (up != null) scope.launch {
                            delay(FLASH)
                            pressed = false
                        } else {
                            pressed = false
                        }
                    }
                }
            },
        contentAlignment = Alignment.Center,
    ) {
        val color = if (held == ModifierState.LOCKED) goatty.onAccent.c else if (on) goatty.accentText.c else goatty.text.c
        val icon = key.icon()
        if (icon != null) Glyph(icon, null, 19.dp, color) else Text(key.label, color = color, maxLines = 1, softWrap = false, style = MaterialTheme.typography.labelLarge)
        if (key.variants.isNotEmpty()) {
            Box(Modifier.align(Alignment.TopEnd).padding(4.dp).size(3.dp).background(goatty.faint.c, MaterialTheme.shapes.small))
        }
        if (popup) {
            Variants(key.variants, hovered, spot, onPick = {
                popup = false
                send(it.action, false)
            }) { popup = false }
        }
    }
}

/** A finger that goes on to scroll has left its place by then. */
private const val SETTLE = 90L
private const val FLASH = 70L

/** Follows the finger until it's up; nobody else gets its movements. */
private suspend fun AwaitPointerEventScope.hold(onMove: (Offset) -> Unit) {
    while (true) {
        val e = awaitPointerEvent()
        e.changes.forEach { it.consume() }
        val c = e.changes.firstOrNull { it.pressed } ?: return
        onMove(c.position)
    }
}

/** Calls [again] every [every] milliseconds until the finger is up. */
private suspend fun AwaitPointerEventScope.repeating(every: () -> Long, onMove: (Offset) -> Unit = {}, again: () -> Unit) {
    var next = SystemClock.uptimeMillis() + every()
    while (true) {
        val left = next - SystemClock.uptimeMillis()
        val e = if (left <= 0) null else withTimeoutOrNull(left) { awaitPointerEvent() }
        if (e == null) {
            again()
            next = SystemClock.uptimeMillis() + every()
            continue
        }
        e.changes.forEach { it.consume() }
        val c = e.changes.firstOrNull { it.pressed } ?: return
        onMove(c.position)
    }
}

/** Where the variants are, above their key and inside the window. */
private class PopupSpot : PopupPositionProvider {
    var x = 0
    var width = 0

    override fun calculatePosition(anchorBounds: IntRect, windowSize: IntSize, layoutDirection: LayoutDirection, popupContentSize: IntSize): IntOffset {
        width = popupContentSize.width
        x = (anchorBounds.center.x - width / 2).coerceIn(0, (windowSize.width - width).coerceAtLeast(0))
        return IntOffset(x, anchorBounds.top - popupContentSize.height)
    }

    /** The variant under a point in the window; -1: outside. */
    fun cell(at: Float, count: Int): Int {
        if (width == 0 || at < x || at >= x + width) return -1
        return ((at - x) * count / width).toInt().coerceIn(0, count - 1)
    }
}

@Composable
private fun Variants(variants: List<KeyVariant>, hovered: Int, spot: PopupSpot, onPick: (KeyVariant) -> Unit, onDismiss: () -> Unit) {
    Popup(spot, onDismiss, PopupProperties(focusable = false)) {
        Surface(Modifier.padding(bottom = 6.dp), MaterialTheme.shapes.medium, goatty.popover.c, goatty.text.c, shadowElevation = 6.dp) {
            Row {
                variants.forEachIndexed { i, v ->
                    Box(
                        Modifier.size(52.dp, 50.dp).background(if (i == hovered) goatty.accent.c else Color.Transparent).clickable { onPick(v) },
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(v.label, color = if (i == hovered) goatty.onAccent.c else goatty.text.c, maxLines = 1, style = MaterialTheme.typography.labelLarge)
                    }
                }
            }
        }
    }
}

private enum class Way(val key: String) { UP("up"), DOWN("down"), LEFT("left"), RIGHT("right") }

private fun way(x: Float, y: Float): Way = when {
    abs(x) > abs(y) -> if (x < 0) Way.LEFT else Way.RIGHT
    y < 0 -> Way.UP
    else -> Way.DOWN
}

/**
 * All four arrows in one key: tap a side for one step, or put the finger down
 * and pull. The further, the faster it repeats.
 */
@Composable
private fun Stick(settings: Settings, onKey: (KeyAction, Boolean) -> Unit, place: Modifier) {
    val haptic = rememberHaptics(settings.haptics)
    val send by rememberUpdatedState(onKey)
    var pulled by remember { mutableStateOf(Offset.Zero) }
    var active by remember { mutableStateOf<Way?>(null) }
    val density = LocalDensity.current
    val dead = with(density) { 10.dp.toPx() }
    val far = with(density) { 70.dp.toPx() }

    Box(
        place.clip(MaterialTheme.shapes.small).background(if (active != null) goatty.controlHover.c else goatty.control.c)
            .semantics(mergeDescendants = true) {
                role = Role.Button
                contentDescription = "Arrow keys"
                customActions = Way.entries.map { w ->
                    CustomAccessibilityAction(w.key.replaceFirstChar(Char::uppercase)) {
                        send(KeyAction.Key(w.key), false)
                        true
                    }
                }
            }
            .pointerInput(Unit) {
                awaitEachGesture {
                    val down = awaitFirstDown()
                    // The row must not scroll with it.
                    down.consume()
                    var sent = false
                    fun fire(w: Way, repeat: Boolean) {
                        haptic(if (repeat) HapticFeedbackConstants.CLOCK_TICK else HapticFeedbackConstants.KEYBOARD_TAP)
                        send(KeyAction.Key(w.key), repeat)
                        sent = true
                    }
                    val side = way((down.position.x - size.width / 2f) / size.width, (down.position.y - size.height / 2f) / size.height)
                    val start = SystemClock.uptimeMillis()
                    try {
                        repeating(
                            every = {
                                val d = hypot(pulled.x, pulled.y)
                                when {
                                    active == null -> 30
                                    d <= dead -> 90
                                    else -> (170 - 130 * ((d - dead) / (far - dead)).coerceIn(0f, 1f)).toLong()
                                }
                            },
                            onMove = { at ->
                                pulled = at - down.position
                                if (hypot(pulled.x, pulled.y) > dead) {
                                    val w = way(pulled.x, pulled.y)
                                    if (w != active) {
                                        active = w
                                        fire(w, false)
                                    }
                                }
                            },
                        ) {
                            val w = active
                            if (w != null) {
                                fire(w, true)
                            } else if (SystemClock.uptimeMillis() - start > viewConfiguration.longPressTimeoutMillis) {
                                // Held on one side without pulling.
                                active = side
                                fire(side, false)
                            }
                        }
                        if (!sent) fire(side, false)
                    } finally {
                        pulled = Offset.Zero
                        active = null
                    }
                }
            },
        contentAlignment = Alignment.Center,
    ) {
        val lit = { w: Way -> if (active == w) w else null }
        Glyph(R.drawable.ic_chevron_left, null, 14.dp, tone(lit(Way.LEFT)), Modifier.align(Alignment.CenterStart).padding(start = 5.dp))
        Glyph(R.drawable.ic_chevron_right, null, 14.dp, tone(lit(Way.RIGHT)), Modifier.align(Alignment.CenterEnd).padding(end = 5.dp))
        Glyph(R.drawable.ic_chevron_up, null, 13.dp, tone(lit(Way.UP)), Modifier.align(Alignment.TopCenter))
        Glyph(R.drawable.ic_chevron_down, null, 13.dp, tone(lit(Way.DOWN)), Modifier.align(Alignment.BottomCenter))
        val limit = with(density) { 9.dp.toPx() }
        val d = hypot(pulled.x, pulled.y).coerceAtLeast(1f)
        val s = minOf(1f, limit / d)
        Box(
            Modifier.offset { IntOffset((pulled.x * s).roundToInt(), (pulled.y * s).roundToInt()) }.size(12.dp)
                .background(if (active != null) goatty.accent.c else goatty.muted.c, MaterialTheme.shapes.extraLarge),
        )
    }
}

@Composable
private fun tone(lit: Way?) = if (lit != null) goatty.accent.c else goatty.muted.c
