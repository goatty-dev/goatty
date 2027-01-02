package dev.goatty.mobile.terminal

import android.animation.ObjectAnimator
import android.animation.ValueAnimator
import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Rect
import android.os.SystemClock
import android.util.TypedValue
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.PointerIcon
import android.view.View
import android.view.accessibility.AccessibilityNodeProvider
import android.view.inputmethod.CursorAnchorInfo
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import dev.goatty.mobile.core.CellPos
import dev.goatty.mobile.core.CellSize
import dev.goatty.mobile.core.LinkMark
import dev.goatty.mobile.core.Scrolled
import kotlin.math.abs
import kotlin.math.floor
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/**
 * A terminal: draws the pane's frames, and turns touches, keys and the
 * keyboard app's edits into input for it. Knows nothing of the app around it
 * but [host].
 */
@SuppressLint("ViewConstructor")
class TerminalView(context: Context) : View(context) {
    var host: TerminalHost? = null
    var source: TerminalSource? = null
        private set

    private val list = DisplayList()
    private val painter = GridPainter({ id, into -> source?.image(id, into) ?: false })
    private val stats = Stats(resources.displayMetrics.density)
    private var fonts: FontSet? = null
    var options = TerminalOptions()
        private set
    internal val metrics get() = painter.metrics

    /** Only shows what a pane has: no touch, no typing, no say in the shell's size. */
    var still = false
        set(value) {
            field = value
            isFocusable = !value
            isFocusableInTouchMode = !value
            importantForAccessibility = if (value) IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS else IMPORTANT_FOR_ACCESSIBILITY_YES
        }

    /** The core has something new to draw. */
    @Volatile private var dirty = true
    private var forget = true
    private var status: TerminalStatus? = null
    private var seenState = -1

    // ---- where things are ----

    private var padding = 0f
    internal val touch = Touch(this)

    /** Between two lines, and past the first or the last one. */
    private val travel = Travel()

    /** Lines scrolled since the last frame, which the frame doesn't know of. */
    private var ahead = 0
    private var zoom = 1f
    private var panX = 0f
    private val density = resources.displayMetrics.density

    // ---- typing ----

    private val shadow = ImeShadow(::sendText, ::moveCursor)
    private val keys = HardwareKeys()
    private var monitorCursor = false
    private val ime get() = context.getSystemService(InputMethodManager::class.java)

    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    private var blinkOn = true
    private var lastInput = 0L

    /** Links to underline. */
    internal var marks: List<LinkMark> = emptyList()
        set(value) {
            if (field != value) {
                field = value
                invalidate()
            }
        }

    init {
        isFocusable = true
        isFocusableInTouchMode = true
        defaultFocusHighlightEnabled = false
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_YES
        isHapticFeedbackEnabled = true
    }

    internal val access = RowAccess(this)

    override fun getAccessibilityNodeProvider(): AccessibilityNodeProvider = access

    // ---- set up ----

    fun show(next: TerminalSource?) {
        if (source === next) return
        if (!still) source?.focus(false)
        touch.cancel()
        source = next
        painter.forget()
        list.clear()
        forget = true
        travel.reset()
        ahead = 0
        zoom = 1f
        panX = 0f
        status = null
        marks = emptyList()
        forgetTyped()
        access.reset()
        if (!still) next?.focus(hasWindowFocus() && isFocused)
        if (width > 0) resizeNow()
        paneDirty()
    }

    fun apply(next: TerminalOptions, faces: FontSet) {
        val old = options
        val first = fonts == null
        options = next
        val grid = first || fonts !== faces || old.textSize != next.textSize || old.lineHeight != next.lineHeight ||
            old.ligatures != next.ligatures || old.padding != next.padding || old.minColumns != next.minColumns
        fonts = faces
        if (grid) measureText()
        if (first || old.composing != next.composing || old.incognito != next.incognito) {
            shadow.holdComposing = next.composing
            ime.restartInput(this)
        }
        if (old.cursorBlink != next.cursorBlink) restartBlink()
        invalidate()
    }

    private fun measureText() {
        val faces = fonts ?: return
        val px = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, options.textSize, resources.displayMetrics)
        painter.metrics = Metrics(faces, px, options.lineHeight, options.ligatures)
        // Whole pixels, or every edge is a blend of two colors.
        padding = (options.padding * density).roundToInt().toFloat()
        travel.align()
        if (width > 0) resizeSoon()
        invalidate()
    }

    /** Called on any thread when the core has a new frame. */
    fun paneDirty() {
        dirty = true
        postInvalidateOnAnimation()
    }

    // ---- size ----

    /** The view's size in cells; null before it's laid out. */
    fun cellSize(): CellSize? {
        val m = metrics ?: return null
        if (width == 0 || height == 0) return null
        val cols = floor((width - 2 * padding) / m.cellWidth).toInt().coerceAtLeast(max(2, options.minColumns))
        val rows = floor((height - 2 * padding) / m.cellHeight).toInt().coerceAtLeast(1)
        return CellSize(cols.toUInt(), rows.toUInt(), m.cellWidth.toUInt(), m.cellHeight.toUInt())
    }

    private val resize = Runnable { resizeNow() }

    /**
     * The keyboard slides in over many frames, and a pinch goes through many
     * text sizes: the shell only hears of the last one.
     */
    private fun resizeSoon() {
        removeCallbacks(resize)
        postDelayed(resize, RESIZE_DELAY)
    }

    private fun resizeNow() {
        removeCallbacks(resize)
        if (!still) cellSize()?.let { source?.resize(it) }
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        if (oldw == 0) resizeNow() else resizeSoon()
        systemGestureExclusionRects = emptyList()
    }

    /** Pixels to move the grid up so that the cursor stays in view while the grid is taller than the view. */
    private fun lift(m: Metrics): Float {
        val room = height - 2 * padding
        val over = list.rows * m.cellHeight * scale(m) - room
        if (over <= 0f) return 0f
        if (list.displayOffset > 0 || list.caretRow < 0) return over
        return ((list.caretRow + 1) * m.cellHeight * scale(m) - room).coerceIn(0f, over)
    }

    /** Another client's grid may be wider than the phone. */
    internal fun scale(m: Metrics): Float {
        if (!list.valid || !list.watching) return 1f
        val fit = (width - 2 * padding) / (list.cols * m.cellWidth)
        return (min(1f, max(fit, MIN_FIT)) * zoom).coerceIn(MIN_FIT, 3f)
    }

    private fun originX(m: Metrics): Float {
        val s = scale(m)
        val wide = list.cols * m.cellWidth * s
        val room = width - 2 * padding
        if (wide <= room) return (padding + (room - wide) / 2).roundToInt().toFloat()
        return (padding - panX.coerceIn(0f, wide - room)).roundToInt().toFloat()
    }

    private fun originY(m: Metrics) = (padding - lift(m) + travel.fraction * scale(m) + travel.pull).roundToInt().toFloat()

    /** The cell under a point, also outside the grid's rows. */
    internal fun cellAt(x: Float, y: Float): CellPos {
        val m = metrics ?: return CellPos(0u, 0)
        val s = scale(m)
        val col = floor((x - originX(m)) / (m.cellWidth * s)).toInt()
        val row = floor((y - originY(m)) / (m.cellHeight * s)).toInt()
        val cols = if (list.valid) list.cols else 1
        return CellPos(col.coerceIn(0, max(0, cols - 1)).toUInt(), row)
    }

    internal fun clamped(at: CellPos) = CellPos(at.col, at.row.coerceIn(0, max(0, rows - 1)))

    internal val rows get() = if (list.valid) list.rows else 0
    internal val watching get() = list.valid && list.watching

    /** A cell's rectangle in the view. */
    internal fun cellRect(col: Int, row: Int, out: Rect) {
        val m = metrics ?: return
        val s = scale(m)
        val x = originX(m) + col * m.cellWidth * s
        val y = originY(m) + row * m.cellHeight * s
        out.set(x.roundToInt(), y.roundToInt(), (x + m.cellWidth * s).roundToInt(), (y + m.cellHeight * s).roundToInt())
    }

    /** How far the grid can be moved sideways; 0: it fits. */
    private fun panLimit(m: Metrics) = if (!list.valid) 0f else (list.cols * m.cellWidth * scale(m) - (width - 2 * padding)).coerceAtLeast(0f)

    internal val pans get() = metrics?.let { panLimit(it) > 0f } == true

    /** Whether there's more to see when the finger moves by [dx]. */
    internal fun canPan(dx: Float): Boolean {
        val limit = panLimit(metrics ?: return false)
        val at = panX.coerceIn(0f, limit)
        return if (dx > 0) at > 0.5f else at < limit - 0.5f
    }

    internal fun pan(dx: Float): Boolean {
        val limit = panLimit(metrics ?: return false)
        if (limit <= 0f) return false
        panX = (panX.coerceIn(0f, limit) - dx).coerceIn(0f, limit)
        invalidate()
        return true
    }

    internal fun zoomBy(factor: Float) {
        zoom = (zoom * factor).coerceIn(0.5f, 8f)
        invalidate()
    }

    // ---- scrolling ----

    /** Lines over and under the view that are here, not only at the host. */
    private val above get() = if (list.valid) (list.history - list.displayOffset - ahead).coerceAtLeast(0) else 0
    private val below get() = if (list.valid) (list.displayOffset + ahead).coerceAtLeast(0) else 0

    /** Older lines are on their way: the first one here isn't the first one. */
    internal val awaitsOlder get() = list.valid && list.unfetched > 0

    /** Move the text by [dy] pixels, down for older output. Returns what an end was in the way of. */
    private fun travelBy(dy: Float): Float {
        val pane = source ?: return 0f
        val m = metrics ?: return 0f
        val s = scale(m)
        val step = travel.by(dy / s, m.cellHeight.toFloat(), above, below)
        if (step.lines != 0 && pane.scrollHistory(step.lines) is Scrolled.History) ahead += step.lines
        invalidate()
        return step.rest * s
    }

    /** A fling moves the text by [dy]. False at an end. */
    internal fun scrollPixels(dy: Float) = abs(travelBy(dy)) < 0.5f

    /** A finger moves the text by [dy]. Past an end the text gives way, less and less. */
    internal fun dragPixels(dy: Float) {
        travel.give = GIVE * density
        val left = travel.loosen(dy)
        val rest = if (left != 0f) travelBy(left) else 0f
        if (rest != 0f) travel.pullOn(rest)
        invalidate()
    }

    /** The finger is gone, or a fling got to an end with [velocity]: back to where the text belongs. */
    internal fun spring(velocity: Float = 0f) {
        travel.give = GIVE * density
        if (!ValueAnimator.areAnimatorsEnabled()) {
            if (travel.pull != 0f) invalidate()
            travel.release(0)
            travel.spring(Long.MAX_VALUE)
            return
        }
        travel.release(SystemClock.uptimeMillis(), if (velocity == 0f) 0f else travel.bump(velocity))
        postInvalidateOnAnimation()
    }

    /** Pixels to the nearest whole line. */
    internal fun toLine(): Float {
        val m = metrics ?: return 0f
        val part = travel.fraction
        return (if (part > m.cellHeight / 2f) m.cellHeight - part else -part) * scale(m)
    }

    /** Whole lines, for what scrolls by lines. */
    internal fun align() {
        travel.align()
        invalidate()
    }

    /** [lines] from the newest one, as far as they are here. */
    fun scrollTo(lines: Int) {
        touch.stopFling()
        travel.reset()
        source?.scrollTo(lines.toUInt())
        invalidate()
    }

    fun scrollToBottom() {
        touch.stopFling()
        travel.reset()
        source?.scrollToBottom()
        invalidate()
    }

    override fun computeScroll() {
        touch.fling()
        if (travel.spring(SystemClock.uptimeMillis())) postInvalidateOnAnimation()
    }

    // ---- drawing ----

    private fun pull() {
        val pane = source ?: return
        dirty = false
        val start = System.nanoTime()
        val drop = forget
        val alive = list.read { into -> pane.frame(into, drop) }
        if (!alive) return
        forget = false
        ahead = 0
        painter.take(list)
        stats.pulled(System.nanoTime() - start, painter.fresh)
        // The oldest lines went away under it.
        if (above == 0 && travel.fraction != 0f) travel.align()
        removeCallbacks(expire)
        if (list.predictionMs >= 0) postDelayed(expire, list.predictionMs + 1L)
        if (list.stateSeq != seenState) {
            seenState = list.stateSeq
            touch.paneChanged()
        }
        if (!list.hasSelection) touch.selectionGone() else touch.selectionMoved()
        if (marks.isNotEmpty() && !touch.hovering) marks = emptyList()
        val now = TerminalStatus(
            list.cols, list.rows, list.displayOffset, list.history + list.unfetched, list.newOutput, list.watching, list.connected, list.hasSelection,
        )
        if (now != status) {
            status = now
            // Not in the middle of drawing.
            post { host?.onStatus(now) }
        }
        access.changed()
    }

    private val expire = Runnable { source?.expirePredictions() }

    override fun onDraw(canvas: Canvas) {
        if (dirty) pull()
        val m = metrics
        // What the finger pulled for has arrived.
        if (m != null && touch.movesText) {
            val lines = travel.adopt(m.cellHeight.toFloat(), above)
            if (lines != 0) source?.scrollHistory(lines)
            if (dirty) pull()
        }
        if (m == null || !list.valid) return
        val start = System.nanoTime()
        // Compose lets a view draw outside of itself, over the bar above.
        canvas.clipRect(0, 0, width, height)
        canvas.drawColor(list.background)
        val s = scale(m)
        followCursor(m, s)
        canvas.save()
        // The rows above the first one are drawn for scrolling. None of them looks out at the top.
        canvas.clipRect(0f, padding, width.toFloat(), height.toFloat())
        canvas.translate(originX(m), originY(m))
        if (s != 1f) canvas.scale(s, s)
        painter.draw(canvas, list)
        drawMarks(canvas, m)
        drawCursor(canvas, m)
        drawPreedit(canvas, m)
        canvas.restore()
        touch.draw(canvas, list)
        if (!list.connected) canvas.drawColor(GridPainter.fade(list.background, 0.45f))
        stats.drawn(System.nanoTime() - start)
        if (options.stats) {
            stats.draw(canvas, m, width)
        }
        if (monitorCursor) tellCursor()
    }

    /** A grid wider than the view: keep the cursor in sight when it moves. */
    private var followed = -1

    private fun followCursor(m: Metrics, s: Float) {
        if (list.caretCol < 0 || list.caretCol == followed) return
        followed = list.caretCol
        val room = width - 2 * padding
        val x = list.caretCol * m.cellWidth * s
        val limit = list.cols * m.cellWidth * s - room
        if (limit <= 0) return
        if (x < panX + room * 0.1f || x > panX + room * 0.9f) panX = (x - room / 2).coerceIn(0f, limit)
    }

    private fun drawMarks(canvas: Canvas, m: Metrics) {
        paint.color = options.accent
        for (mark in marks) {
            val y = mark.row.toInt() * m.cellHeight + m.underline
            canvas.drawRect((mark.start.toInt() * m.cellWidth).toFloat(), y, (mark.end.toInt() * m.cellWidth).toFloat(), y + m.stroke, paint)
        }
    }

    private fun drawCursor(canvas: Canvas, m: Metrics) {
        if (list.cursorCol < 0 || shadow.pending.isNotEmpty()) return
        // In a picture it looks like it will in a moment.
        val active = (still || isFocused && hasWindowFocus()) && list.connected
        if (active && options.cursorBlink && !blinkOn) return
        val x = (list.cursorCol * m.cellWidth).toFloat()
        val y = (list.cursorRow * m.cellHeight).toFloat()
        val w = (list.cursorCells * m.cellWidth).toFloat()
        val h = m.cellHeight.toFloat()
        paint.color = list.cursorColor
        val thick = max(2f, density * 2)
        if (!active) {
            paint.style = Paint.Style.STROKE
            paint.strokeWidth = m.stroke
            canvas.drawRect(x + m.stroke / 2, y + m.stroke / 2, x + w - m.stroke / 2, y + h - m.stroke / 2, paint)
            paint.style = Paint.Style.FILL
            return
        }
        when (list.cursorShape) {
            UNDERLINE -> canvas.drawRect(x, y + h - thick, x + w, y + h, paint)
            BEAM -> canvas.drawRect(x, y, x + thick, y + h, paint)
            else -> {
                canvas.drawRect(x, y, x + w, y + h, paint)
                if (list.cursorTextLen > 0) {
                    canvas.save()
                    canvas.translate(0f, y)
                    painter.run(
                        canvas, m, x, list.cursorCells, list.cursorTextColor, list.cursorTextStyle, list.text, list.cursorText, list.cursorTextLen,
                    )
                    canvas.restore()
                }
            }
        }
    }

    /** What the keyboard is composing, over the grid at the cursor. */
    private fun drawPreedit(canvas: Canvas, m: Metrics) {
        val text = shadow.pending
        if (text.isEmpty() || list.caretCol < 0) return
        val p = m.paint(0)
        val wide = FontSet.widthOf(p, text)
        val room = (list.cols * m.cellWidth).toFloat()
        val x = (list.caretCol * m.cellWidth).toFloat().coerceAtMost(room - wide).coerceAtLeast(0f)
        val y = (list.caretRow * m.cellHeight).toFloat()
        paint.color = list.background
        canvas.drawRect(x, y, x + wide, y + m.cellHeight, paint)
        p.color = list.cursorColor
        canvas.drawText(text, x, y + m.baseline, p)
        paint.color = list.cursorColor
        canvas.drawRect(x, y + m.underline, x + wide, y + m.underline + m.stroke, paint)
        val at = x + FontSet.widthOf(p, text.substring(0, shadow.pendingCursor))
        canvas.drawRect(at, y, at + density * 2, y + m.cellHeight, paint)
    }

    // ---- the cursor's blinking ----

    private val blink = object : Runnable {
        override fun run() {
            // An idle terminal draws nothing, so the cursor rests after a while.
            if (SystemClock.uptimeMillis() - lastInput > BLINK_FOR) {
                blinkOn = true
            } else {
                blinkOn = !blinkOn
                postDelayed(this, BLINK)
            }
            invalidate()
        }
    }

    private fun restartBlink() {
        lastInput = SystemClock.uptimeMillis()
        removeCallbacks(blink)
        blinkOn = true
        if (options.cursorBlink && isFocused && hasWindowFocus()) postDelayed(blink, BLINK)
    }

    override fun onDetachedFromWindow() {
        removeCallbacks(blink)
        removeCallbacks(expire)
        removeCallbacks(resize)
        touch.cancel()
        access.stop()
        super.onDetachedFromWindow()
    }

    override fun onFocusChanged(gainFocus: Boolean, direction: Int, previouslyFocusedRect: Rect?) {
        super.onFocusChanged(gainFocus, direction, previouslyFocusedRect)
        source?.focus(gainFocus && hasWindowFocus())
        restartBlink()
        invalidate()
    }

    override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
        super.onWindowFocusChanged(hasWindowFocus)
        source?.focus(hasWindowFocus && isFocused)
        restartBlink()
        invalidate()
    }

    // ---- typing ----

    /** False, with a hint to the user, while input would go nowhere. */
    private fun reachable(): Boolean {
        if (source == null) return false
        if (!list.valid || list.connected) return true
        host?.onRefused()
        return false
    }

    private fun typed() {
        travel.reset()
        touch.stopFling()
        stats.typed()
        restartBlink()
    }

    private var refused = false

    /** A short no, for what was typed into nothing. */
    fun shake() {
        if (translationX != 0f) return
        ObjectAnimator.ofFloat(this, TRANSLATION_X, 0f, -7f * density, 6f * density, -4f * density, 2f * density, 0f).setDuration(240).start()
    }

    private fun sendText(delete: Int, text: String) {
        if (!reachable()) {
            refused = true
            return
        }
        typed()
        source?.text(delete.toUInt(), text)
    }

    private fun moveCursor(by: Int) {
        val code = if (by < 0) KeyEvent.KEYCODE_DPAD_LEFT else KeyEvent.KEYCODE_DPAD_RIGHT
        repeat(minOf(abs(by), 200)) { press(KeyEvent(KeyEvent.ACTION_DOWN, code)) }
    }

    /** The keyboard app finished an edit. */
    internal fun imeChanged() {
        val modified = host?.modifierHeld() == true
        shadow.flush()
        // "Ctrl", "c": the letter isn't part of the line. Neither is what
        // never got there.
        if (refused) shadow.reset()
        refused = false
        if (modified && shadow.pending.isEmpty() && shadow.length > 0) shadow.reset()
        ime.updateSelection(this, shadow.selectionStart, shadow.selectionEnd, shadow.composingStart, shadow.composingEnd)
        invalidate()
    }

    /** The line changed without the keyboard app: it must not correct what it remembers. */
    fun forgetTyped() {
        val composing = shadow.composingStart >= 0
        if (shadow.length == 0 && !composing) return
        shadow.reset()
        if (composing) ime.restartInput(this) else ime.updateSelection(this, 0, 0, -1, -1)
        invalidate()
    }

    /** Something else wrote to the terminal (the key bar, a paste). */
    fun wrote() {
        forgetTyped()
        typed()
    }

    internal fun pressEnter() {
        press(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_ENTER))
    }

    /** A paste like any other, with the same questions. */
    internal fun imePaste(text: String) {
        if (!reachable()) return
        host?.onPaste(text)
        // The keyboard app believes the text is in its field.
        post {
            shadow.reset()
            ime.restartInput(this)
        }
    }

    /** Key events from the keyboard app. */
    internal fun imeKey(e: KeyEvent) {
        if (e.action == KeyEvent.ACTION_DOWN && e.keyCode == KeyEvent.KEYCODE_DEL && e.metaState and KeyEvent.META_CTRL_ON == 0 && shadow.length > 0) {
            shadow.delete(1, 0)
            imeChanged()
            return
        }
        dispatchKeyEvent(e)
    }

    private fun press(e: KeyEvent): Boolean {
        val key = keys.map(e) ?: return keyWaits(e)
        if (e.action == KeyEvent.ACTION_DOWN) {
            val action = host?.shortcut(key)
            if (action != null && host?.onAction(action) == true) return true
            if (!reachable()) return true
            forgetTyped()
            typed()
        }
        source?.key(key)
        return true
    }

    /** A dead key is ours too, though nothing is sent yet. */
    private fun keyWaits(e: KeyEvent) = e.getUnicodeChar(e.metaState) != 0

    /**
     * Keys of a real keyboard, before the keyboard app sees them: it hands some back as text and some as keys, and
     * quick ones overtake each other. Only composing (Japanese on a real keyboard) needs it.
     */
    override fun onKeyPreIme(keyCode: Int, event: KeyEvent): Boolean {
        if (options.composing || source == null || HardwareKeys.isSystem(keyCode)) return super.onKeyPreIme(keyCode, event)
        // Of a Ctrl without its letter, Gboard makes one for its own next key: backspace then takes a whole word.
        if (HardwareKeys.isModifier(keyCode)) return true
        return when (event.action) {
            KeyEvent.ACTION_DOWN -> onKeyDown(keyCode, event)
            KeyEvent.ACTION_UP -> onKeyUp(keyCode, event)
            else -> false
        }
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean {
        if (HardwareKeys.isSystem(keyCode)) {
            val action = when (keyCode) {
                KeyEvent.KEYCODE_VOLUME_UP -> "volume_up"
                KeyEvent.KEYCODE_VOLUME_DOWN -> "volume_down"
                else -> null
            }
            return (action != null && host?.onAction(action) == true) || super.onKeyDown(keyCode, event)
        }
        if (HardwareKeys.isModifier(keyCode)) return super.onKeyDown(keyCode, event)
        return press(event) || super.onKeyDown(keyCode, event)
    }

    override fun onKeyUp(keyCode: Int, event: KeyEvent): Boolean {
        if (HardwareKeys.isSystem(keyCode) || HardwareKeys.isModifier(keyCode)) return super.onKeyUp(keyCode, event)
        keys.map(event)?.let { source?.key(it) }
        return true
    }

    @Deprecated("Deprecated in Java")
    override fun onKeyMultiple(keyCode: Int, repeatCount: Int, event: KeyEvent): Boolean {
        @Suppress("DEPRECATION") val text = event.characters
        if (keyCode != KeyEvent.KEYCODE_UNKNOWN || text.isNullOrEmpty()) return super.onKeyMultiple(keyCode, repeatCount, event)
        sendText(0, text)
        return true
    }

    /** Tab and the arrows are keys here, not ways to the next button. */
    override fun onCheckIsTextEditor() = true

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection {
        TerminalConnection.describe(outAttrs, options.composing, options.incognito)
        shadow.reset()
        outAttrs.initialSelStart = 0
        outAttrs.initialSelEnd = 0
        return TerminalConnection(this, shadow)
    }

    fun showKeyboard() {
        requestFocus()
        ime.showSoftInput(this, 0)
    }

    fun hideKeyboard() {
        ime.hideSoftInputFromWindow(windowToken, 0)
    }

    internal fun cursorUpdates(now: Boolean, always: Boolean) {
        monitorCursor = always
        if (now) tellCursor()
    }

    private val screen = IntArray(2)

    /** Tells the keyboard where to put its list of candidates. */
    private fun tellCursor() {
        if (!list.valid || list.caretCol < 0) return
        val r = Rect().also { cellRect(list.caretCol, list.caretRow, it) }
        getLocationOnScreen(screen)
        val info = CursorAnchorInfo.Builder()
            .setMatrix(Matrix().apply { setTranslate(screen[0].toFloat(), screen[1].toFloat()) })
            .setInsertionMarkerLocation(r.left.toFloat(), r.top.toFloat(), r.bottom.toFloat(), r.bottom.toFloat(), CursorAnchorInfo.FLAG_HAS_VISIBLE_REGION)
            .setSelectionRange(shadow.selectionStart, shadow.selectionEnd)
        if (shadow.pending.isNotEmpty()) info.setComposingText(shadow.composingStart, shadow.pending)
        ime.updateCursorAnchorInfo(this, info.build())
    }

    // ---- pointing ----

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(event: MotionEvent) = touch.onTouch(event) || super.onTouchEvent(event)

    override fun onGenericMotionEvent(event: MotionEvent) = touch.onGeneric(event) || super.onGenericMotionEvent(event)

    override fun onHoverEvent(event: MotionEvent) = access.hover(event) || touch.onHover(event) || super.onHoverEvent(event)

    override fun onResolvePointerIcon(event: MotionEvent, pointerIndex: Int): PointerIcon =
        PointerIcon.getSystemIcon(context, if (marks.isNotEmpty()) PointerIcon.TYPE_HAND else PointerIcon.TYPE_TEXT)

    /** For tests and screen readers. */
    internal val frame get() = list

    fun statsSummary() = stats.summary()

    companion object {
        private const val BEAM = 2
        private const val UNDERLINE = 1
        /** Milliseconds the cursor is there, and then isn't. */
        const val BLINK = 530L
        private const val BLINK_FOR = 10_000L
        private const val RESIZE_DELAY = 90L
        private const val MIN_FIT = 0.4f

        /** How far the text can be pulled past an end, in density-independent pixels. */
        private const val GIVE = 72f
    }
}
