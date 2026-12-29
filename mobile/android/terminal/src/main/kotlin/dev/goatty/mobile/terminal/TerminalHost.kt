package dev.goatty.mobile.terminal

import android.content.Context
import android.util.TypedValue
import dev.goatty.mobile.core.CellPos
import dev.goatty.mobile.core.CellSize
import dev.goatty.mobile.core.KeyInput
import dev.goatty.mobile.core.LinkMouse
import dev.goatty.mobile.core.MenuClick
import dev.goatty.mobile.core.Native
import dev.goatty.mobile.core.Pane
import dev.goatty.mobile.core.PaneInterface
import java.nio.ByteBuffer
import kotlin.math.roundToInt

/** A pane of the core, or something like it for tests. */
interface TerminalSource : PaneInterface {
    fun frame(into: ByteBuffer, forget: Boolean): Int
    fun image(id: Long, into: ByteBuffer): Boolean
}

class PaneSource(private val pane: Pane) : TerminalSource, PaneInterface by pane {
    private val number = pane.id().toLong()
    override fun frame(into: ByteBuffer, forget: Boolean) = Native.frame(number, into, forget)
    override fun image(id: Long, into: ByteBuffer) = Native.image(number, id, into)
}

/** What's around the view: menus, sheets, the clipboard. */
interface TerminalHost {
    /** A finger or a mouse button went down on it: it's the one in use now. */
    fun onTouched()

    /** A plain tap: the terminal wants the keyboard. */
    fun onTap()

    /** False: something over the terminal is being typed in, and stays so when the terminal is touched. */
    fun takesFocus(): Boolean = true

    /** A tap on something that looks like a link. */
    fun onLink(at: CellPos)

    /** The terminal menu, at a point in the view. */
    fun onMenu(x: Float, y: Float)

    /** One of the app's or goatty's actions, by name. */
    fun onAction(action: String): Boolean

    /** The keyboard app put in a text of several lines, as from its clipboard. */
    fun onPaste(text: String)

    /** goatty's shortcut for a key press, by its action. */
    fun shortcut(key: KeyInput): String?

    /** Pinched to [size]; the fingers are up when [done]. */
    fun onTextSize(size: Float, done: Boolean)

    /** A finger pulls the whole terminal sideways, by [dx] pixels since it started. */
    fun onSwipe(dx: Float)

    /** It let go with [velocity] pixels per second; null: it wants something else now. */
    fun onSwiped(velocity: Float?)

    fun onStatus(status: TerminalStatus)

    /** The user typed while the computer can't be reached. */
    fun onRefused()

    /** A modifier on the key bar applies to the next key. */
    fun modifierHeld(): Boolean

    /** Ctrl on the key bar, used up by asking. */
    fun takeCtrl(): Boolean
}

/** What the things around the view show. */
data class TerminalStatus(
    val cols: Int,
    val rows: Int,
    /** Lines the view is scrolled back. */
    val offset: Int,
    val history: Int,
    val newOutput: Boolean,
    val watching: Boolean,
    val connected: Boolean,
    val selection: Boolean,
)

/** How the view looks and feels. */
data class TerminalOptions(
    /** In scale-independent pixels. */
    val textSize: Float = 12f,
    val lineHeight: Float = 1.15f,
    val ligatures: Boolean = false,
    /** In density-independent pixels. */
    val padding: Float = 6f,
    val cursorBlink: Boolean = true,
    val composing: Boolean = false,
    /** The keyboard app shall learn nothing. It then hides its clipboard too. */
    val incognito: Boolean = false,
    val pinchZoom: Boolean = true,
    val swipe: Boolean = true,
    /** Taps and drags go to programs that use the mouse. */
    val touchProgram: Boolean = true,
    val haptics: Boolean = true,
    val autoCopy: Boolean = false,
    val scrollLines: Int = 3,
    val touchpadSpeed: Int = 100,
    val menuClick: MenuClick = MenuClick.MENU,
    val middleClickPastes: Boolean = true,
    val linkMouse: LinkMouse = LinkMouse.CTRL_CLICK,
    val accent: Int = 0xff4c8dff.toInt(),
    val stats: Boolean = false,
    /** At least this many columns; what doesn't fit is panned to. 0: as many as fit. */
    val minColumns: Int = 0,
)

/** How large a cell is, to know what fits into an area before there's a view in it. */
class CellMeasure(context: Context, private val options: TerminalOptions, faces: FontSet) {
    private val metrics = context.resources.displayMetrics
    private val cell = Metrics(faces, TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, options.textSize, metrics), options.lineHeight, options.ligatures)
    private val padding = 2 * (options.padding * metrics.density).roundToInt()

    /** Columns in [width] pixels. */
    fun columns(width: Int): Int = (width - padding) / cell.cellWidth

    fun size(width: Int, height: Int): CellSize {
        val cols = maxOf(columns(width), options.minColumns, 2)
        val rows = ((height - padding) / cell.cellHeight).coerceAtLeast(1)
        return CellSize(cols.toUInt(), rows.toUInt(), cell.cellWidth.toUInt(), cell.cellHeight.toUInt())
    }
}
