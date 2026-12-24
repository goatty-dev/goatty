package dev.goatty.mobile.terminal

import android.annotation.SuppressLint
import android.animation.ValueAnimator
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Rect
import android.os.Build
import android.view.ActionMode
import android.view.HapticFeedbackConstants
import android.view.InputDevice
import android.view.Menu
import android.view.MenuItem
import android.view.MotionEvent
import android.view.PointerIcon
import android.view.VelocityTracker
import android.view.View
import android.view.ViewConfiguration
import android.widget.Magnifier
import android.widget.OverScroller
import dev.goatty.mobile.core.CellPos
import dev.goatty.mobile.core.Granularity
import dev.goatty.mobile.core.KeyMods
import dev.goatty.mobile.core.LinkMouse
import dev.goatty.mobile.core.MenuClick
import dev.goatty.mobile.core.MouseKey
import dev.goatty.mobile.core.MousePhase
import dev.goatty.mobile.core.Scrolled
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.roundToInt

/** Fingers, a mouse and a trackpad on a [TerminalView]. */
internal class Touch(private val view: TerminalView) {
    private enum class Doing { NOTHING, WAITING, SCROLLING, SWIPING, PANNING, SELECTING, HANDLE, TWO, PINCHING, HISTORY, IGNORING, MOUSE_SELECT, MOUSE_PROGRAM }

    private enum class Handle { START, END }

    private val config = ViewConfiguration.get(view.context)
    private val slop = config.scaledTouchSlop.toFloat()
    private val density = view.resources.displayMetrics.density
    private val pane get() = view.source
    private val options get() = view.options

    private var doing = Doing.NOTHING
    private var downX = 0f
    private var downY = 0f
    private var lastX = 0f
    private var lastY = 0f
    private var downAt = 0L
    private var velocity: VelocityTracker? = null
    private val scroller = OverScroller(view.context)
    private var flingY = 0

    /** The program in front reacts to drags itself. */
    private var programScrolls = false
    private var programLines = 0f

    /** What the pane was doing when the finger went down. */
    private var usesMouse = false

    private fun haptic(kind: Int) {
        if (options.haptics) view.performHapticFeedback(kind)
    }

    /** Something [dev.goatty.mobile.core.PaneView] tells may have changed. */
    fun paneChanged() {
        val v = pane?.view() ?: return
        usesMouse = v.usesMouse
        programScrolls = v.fullScreen || (v.usesMouse && options.touchProgram)
    }

    fun cancel() {
        view.removeCallbacks(longPress)
        view.removeCallbacks(linkTap)
        view.removeCallbacks(edge)
        stopFling()
        magnifier?.dismiss()
        settleSwipe()
        doing = Doing.NOTHING
        closeToolbar()
        settle()
    }

    // ---- fingers ----

    fun onTouch(e: MotionEvent): Boolean {
        // Only a picture of a terminal: what's around it takes the touch.
        if (pane == null || view.still) return false
        if (e.getToolType(0) == MotionEvent.TOOL_TYPE_MOUSE || e.isFromSource(InputDevice.SOURCE_MOUSE)) return onMouse(e)
        velocity?.follow(e)
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> down(e)
            MotionEvent.ACTION_POINTER_DOWN -> secondDown(e)
            MotionEvent.ACTION_MOVE -> move(e)
            MotionEvent.ACTION_POINTER_UP -> secondUp(e)
            MotionEvent.ACTION_UP -> up(e)
            MotionEvent.ACTION_CANCEL -> {
                endSelecting()
                cancel()
            }
        }
        return true
    }

    /** Where the finger is on the screen: the view itself moves with a swipe. */
    private fun VelocityTracker.follow(e: MotionEvent) {
        val at = MotionEvent.obtain(e)
        at.offsetLocation(e.rawX - e.x, e.rawY - e.y)
        addMovement(at)
        at.recycle()
    }

    private fun down(e: MotionEvent) {
        view.parent?.requestDisallowInterceptTouchEvent(true)
        velocity?.recycle()
        velocity = VelocityTracker.obtain().also { it.follow(e) }
        val rolling = !scroller.isFinished
        stopFling()
        downX = e.x
        downY = e.y
        lastX = e.x
        lastY = e.y
        downAt = e.eventTime
        byTouch = true
        view.host?.onTouched()
        paneChanged()
        programLines = 0f
        val handle = handleAt(e.x, e.y)
        if (handle != null) {
            grab(handle, e)
            return
        }
        // Touching rolling text only stops it.
        doing = if (rolling) Doing.IGNORING else Doing.WAITING
        if (!rolling) view.postDelayed(longPress, ViewConfiguration.getLongPressTimeout().toLong())
    }

    private fun move(e: MotionEvent) {
        val dx = e.x - lastX
        val dy = e.y - lastY
        when (doing) {
            Doing.WAITING, Doing.IGNORING -> if (hypot(e.x - downX, e.y - downY) > slop) {
                view.removeCallbacks(longPress)
                begin(e)
            }
            Doing.SCROLLING -> scroll(dy, e)
            Doing.HISTORY -> two(e)
            Doing.TWO, Doing.PINCHING -> two(e)
            Doing.SWIPING -> view.host?.onSwipe(e.rawX - swipeFrom)
            Doing.PANNING -> {
                view.pan(dx)
                if (dy != 0f) if (view.watching) view.dragPixels(dy) else scroll(dy, e)
            }
            Doing.SELECTING, Doing.HANDLE -> dragSelection(e.x, e.y)
            else -> {}
        }
        lastX = e.x
        lastY = e.y
    }

    private fun begin(e: MotionEvent) {
        val sideways = abs(e.x - downX) > abs(e.y - downY) * 1.5f
        doing = when {
            view.pans && (!sideways || view.canPan(e.x - downX)) -> Doing.PANNING
            sideways && options.swipe && !(usesMouse && options.touchProgram) -> {
                swipeFrom = e.rawX
                Doing.SWIPING
            }
            else -> Doing.SCROLLING
        }
        // The slop isn't part of the movement, or the text would jump.
        lastX = e.x
        lastY = e.y
    }

    /** The finger moves text of goatty's own history. */
    val movesText get() = doing == Doing.SCROLLING || doing == Doing.HISTORY || doing == Doing.PANNING

    /** False when there's nothing more that way. [e]: the finger; null: a fling. */
    private fun scroll(dy: Float, e: MotionEvent?): Boolean {
        if (!programScrolls) {
            if (e == null) return view.scrollPixels(dy)
            view.dragPixels(dy)
            return true
        }
        val h = view.metrics?.cellHeight ?: return false
        programLines += dy / h
        val lines = programLines.toInt()
        if (lines == 0) return true
        programLines -= lines
        val at = view.clamped(view.cellAt(e?.x ?: downX, e?.y ?: downY))
        // It has a screen of its own but leaves scrolling to goatty: like any other text from here on.
        if (pane?.scrollAt(lines, at, KeyMods()) is Scrolled.History) programScrolls = false
        return true
    }

    private fun up(e: MotionEvent) {
        view.removeCallbacks(longPress)
        when (doing) {
            Doing.WAITING -> tap(e)
            Doing.SCROLLING, Doing.PANNING -> release(e)
            Doing.SWIPING -> endSwipe()
            Doing.SELECTING, Doing.HANDLE -> endSelecting()
            else -> settle()
        }
        doing = Doing.NOTHING
        velocity?.recycle()
        velocity = null
    }

    private fun release(e: MotionEvent) {
        val v = velocity ?: return
        v.computeCurrentVelocity(1000, config.scaledMaximumFlingVelocity.toFloat())
        view.spring()
        if (abs(v.yVelocity) > config.scaledMinimumFlingVelocity && e.eventTime - downAt > 20) {
            flingY = 0
            scroller.fling(0, 0, 0, v.yVelocity.roundToInt(), 0, 0, Int.MIN_VALUE, Int.MAX_VALUE)
            view.postInvalidateOnAnimation()
        } else {
            settle()
        }
    }

    fun fling() {
        if (scroller.isFinished) return
        if (!scroller.computeScrollOffset()) {
            settle()
            return
        }
        val dy = scroller.currY - flingY
        flingY = scroller.currY
        // Older lines that are on their way may still come: it waits for them without moving anything.
        if (scroll(dy.toFloat(), null) || (dy > 0 && view.awaitsOlder)) {
            view.postInvalidateOnAnimation()
        } else {
            val speed = scroller.currVelocity
            stopFling()
            view.align()
            view.spring(if (dy > 0) speed else -speed)
        }
    }

    fun stopFling() {
        scroller.forceFinished(true)
        settling?.cancel()
    }

    private var settling: ValueAnimator? = null

    /** Come to rest: back from past an end, and on whole lines. */
    private fun settle() {
        view.spring()
        val way = view.toLine()
        if (abs(way) < 0.5f || programScrolls) return
        var done = 0f
        settling = ValueAnimator.ofFloat(0f, way).setDuration(110).apply {
            addUpdateListener {
                val at = it.animatedValue as Float
                view.scrollPixels(at - done)
                done = at
                // Many small steps don't add up to a whole line.
                if (it.animatedFraction >= 1f) view.align()
            }
            start()
        }
    }

    // ---- taps ----

    private var taps = 0
    private var lastTap = 0L
    private var tapX = 0f
    private var tapY = 0f
    private var linkAt: CellPos? = null

    private val linkTap = Runnable { linkAt?.let { view.host?.onLink(it) } }

    private fun tap(e: MotionEvent) {
        view.removeCallbacks(linkTap)
        val near = hypot(e.x - tapX, e.y - tapY) < config.scaledDoubleTapSlop
        taps = if (near && downAt - lastTap < ViewConfiguration.getDoubleTapTimeout()) taps + 1 else 1
        lastTap = e.eventTime
        tapX = e.x
        tapY = e.y
        val at = view.cellAt(e.x, e.y)
        val hadSelection = view.frame.valid && view.frame.hasSelection
        val ctrl = view.host?.modifierHeld() == true && pane?.linkMarks(at)?.isNotEmpty() == true && view.host?.takeCtrl() == true
        if (usesMouse && options.touchProgram && !hadSelection && !ctrl) {
            click(at)
            view.host?.onTap()
            return
        }
        when {
            taps == 2 -> select(at, Granularity.WORD)
            taps >= 3 -> select(at, Granularity.LINE)
            hadSelection -> pane?.clearSelection()
            else -> {
                val marks = pane?.linkMarks(at).orEmpty()
                if (marks.isEmpty()) {
                    view.host?.onTap()
                } else {
                    view.marks = marks
                    linkAt = at
                    // A second tap selects the word instead.
                    if (ctrl) linkTap.run() else view.postDelayed(linkTap, ViewConfiguration.getDoubleTapTimeout().toLong())
                }
            }
        }
        view.performClick()
    }

    private fun click(at: CellPos) {
        val cell = view.clamped(at)
        pane?.mouse(MouseKey.LEFT, MousePhase.PRESS, cell, KeyMods())
        pane?.mouse(MouseKey.LEFT, MousePhase.RELEASE, cell, KeyMods())
    }

    private fun select(at: CellPos, by: Granularity) {
        pane?.select(view.clamped(at), by)
        finishSelection()
    }

    private val longPress = Runnable {
        if (doing != Doing.WAITING) return@Runnable
        haptic(HapticFeedbackConstants.LONG_PRESS)
        val selected = pane?.select(view.clamped(view.cellAt(downX, downY)), Granularity.WORD)
        if (selected == null || pane?.selectionText().isNullOrBlank()) {
            // Nothing there to select: offer what makes sense on empty ground.
            pane?.clearSelection()
            doing = Doing.IGNORING
            pointed.set(downX.toInt(), (downY - 8 * density).toInt(), downX.toInt() + 1, downY.toInt())
            openToolbar()
            return@Runnable
        }
        doing = Doing.SELECTING
        byWord = true
        closeToolbar()
        magnify(downX, downY)
    }

    // ---- two fingers ----

    private var twoAt = 0L
    private var span = 0f
    private var middleX = 0f
    private var middleY = 0f
    private var startMiddleY = 0f
    private var startMiddleX = 0f
    private var startSize = 0f
    private var pinched = 0f

    private fun spanOf(e: MotionEvent) = hypot(e.getX(1) - e.getX(0), e.getY(1) - e.getY(0))

    private fun secondDown(e: MotionEvent) {
        view.removeCallbacks(longPress)
        if (e.pointerCount != 2 || doing == Doing.SELECTING || doing == Doing.HANDLE) return
        settleSwipe()
        doing = Doing.TWO
        twoAt = e.eventTime
        span = max(1f, spanOf(e))
        middleX = (e.getX(0) + e.getX(1)) / 2
        middleY = (e.getY(0) + e.getY(1)) / 2
        startMiddleX = middleX
        startMiddleY = middleY
        startSize = options.textSize
        pinched = startSize
    }

    private fun two(e: MotionEvent) {
        if (e.pointerCount < 2) return
        val now = max(1f, spanOf(e))
        val y = (e.getY(0) + e.getY(1)) / 2
        if (doing == Doing.TWO) {
            if (options.pinchZoom && abs(now - span) > slop * 2) {
                doing = Doing.PINCHING
                span = now
            } else if (abs(y - startMiddleY) > slop) {
                doing = Doing.HISTORY
            }
        }
        when (doing) {
            Doing.HISTORY -> view.dragPixels(y - middleY)
            Doing.PINCHING -> if (view.watching) {
                view.zoomBy(now / span)
                span = now
            } else {
                val size = ((startSize * now / span) * 2).roundToInt() / 2f
                if (size != pinched) {
                    pinched = size
                    haptic(HapticFeedbackConstants.CLOCK_TICK)
                    view.host?.onTextSize(size, false)
                }
            }
            else -> {}
        }
        middleY = y
    }

    private fun secondUp(e: MotionEvent) {
        if (e.pointerCount > 2) return
        when (doing) {
            Doing.TWO -> if (e.eventTime - twoAt < ViewConfiguration.getLongPressTimeout()) menu(startMiddleX, startMiddleY, usesMouse && options.touchProgram)
            Doing.PINCHING -> if (!view.watching) view.host?.onTextSize(pinched, true)
            Doing.HISTORY -> settle()
            else -> return
        }
        doing = Doing.IGNORING
        // The finger that stays doesn't start something new by itself.
        val stays = 1 - e.actionIndex
        downX = e.getX(stays)
        downY = e.getY(stays)
        lastX = downX
        lastY = downY
        doing = Doing.NOTHING
    }

    /** A two-finger tap, or the right mouse button. */
    private fun menu(x: Float, y: Float, program: Boolean) {
        val at = view.clamped(view.cellAt(x, y))
        if (program && options.menuClick != MenuClick.ALWAYS) {
            pane?.mouse(MouseKey.RIGHT, MousePhase.PRESS, at, KeyMods())
            pane?.mouse(MouseKey.RIGHT, MousePhase.RELEASE, at, KeyMods())
            return
        }
        when (options.menuClick) {
            MenuClick.MENU, MenuClick.ALWAYS -> {
                haptic(HapticFeedbackConstants.CONTEXT_CLICK)
                view.host?.onMenu(x, y)
            }
            MenuClick.PASTE -> view.host?.onAction(if (view.frame.valid && view.frame.hasSelection) "copy" else "paste")
            MenuClick.OFF -> {}
        }
    }

    // ---- the next tab or pane ----

    private var swipeFrom = 0f

    private fun endSwipe() {
        val v = velocity
        v?.computeCurrentVelocity(1000, config.scaledMaximumFlingVelocity.toFloat())
        view.host?.onSwiped(v?.xVelocity ?: 0f)
    }

    /** Given up: it goes back to where it was. */
    private fun settleSwipe() {
        if (doing == Doing.SWIPING) view.host?.onSwiped(null)
    }

    // ---- selecting ----

    private var byWord = false
    private var grabbed = Handle.END
    private var grabX = 0f
    private var grabY = 0f
    private var dragX = 0f
    private var dragY = 0f
    private var scrolling = 0

    private fun grab(handle: Handle, e: MotionEvent) {
        grabbed = handle
        val spot = spotOf(handle)
        grabX = e.x - spot.first
        // The middle of the line above the handle is what's pointed at.
        grabY = e.y - (spot.second - (view.metrics?.cellHeight ?: 0) / 2f)
        doing = Doing.HANDLE
        byWord = false
        toolbar?.hide(ActionMode.DEFAULT_HIDE_DURATION.toLong())
    }

    private fun dragSelection(x: Float, y: Float) {
        dragX = x
        dragY = y
        updateSelection()
        magnify(x - if (byWord) 0f else grabX, y - if (byWord) 0f else grabY)
        val py = y - if (byWord) 0f else grabY
        val h = view.metrics?.cellHeight ?: return
        // Past the edge it scrolls, faster with the distance.
        val next = when {
            py < 0 -> (1 + (-py / h)).toInt().coerceAtMost(8)
            py > view.height -> -(1 + ((py - view.height) / h)).toInt().coerceAtMost(8)
            else -> 0
        }
        if (next != 0 && scrolling == 0) view.postDelayed(edge, EDGE_STEP)
        scrolling = next
    }

    private val edge = object : Runnable {
        override fun run() {
            if (scrolling == 0 || (doing != Doing.SELECTING && doing != Doing.HANDLE && doing != Doing.MOUSE_SELECT)) return
            view.align()
            pane?.scrollHistory(scrolling)
            updateSelection()
            view.postDelayed(this, EDGE_STEP)
        }
    }

    private fun updateSelection() {
        val p = pane ?: return
        if (byWord || doing == Doing.MOUSE_SELECT) {
            p.selectTo(view.clamped(view.cellAt(dragX, dragY)))
            return
        }
        val now = p.selection() ?: return
        val anchor = if (grabbed == Handle.END) now.start else now.end
        // Handles sit between two cells: take the one inside the selection.
        val half = (view.metrics ?: return).let { it.cellWidth * view.scale(it) / 2 }
        val inside = if (grabbed == Handle.END) -half else half
        val to = view.clamped(view.cellAt(dragX - grabX + inside, dragY - grabY))
        val before = now
        p.selectRange(anchor, to)
        val crossed = compare(to, anchor) != 0 && (compare(to, anchor) < 0) == (grabbed == Handle.END)
        if (crossed) grabbed = if (grabbed == Handle.END) Handle.START else Handle.END
        if (p.selection() != before) haptic(HapticFeedbackConstants.TEXT_HANDLE_MOVE)
    }

    private fun compare(a: CellPos, b: CellPos) = if (a.row != b.row) a.row.compareTo(b.row) else a.col.compareTo(b.col)

    private fun endSelecting() {
        if (doing != Doing.SELECTING && doing != Doing.HANDLE) return
        scrolling = 0
        view.removeCallbacks(edge)
        magnifier?.dismiss()
        finishSelection()
    }

    private fun finishSelection() {
        if (pane?.selection() == null) return
        if (options.autoCopy) view.host?.onAction("auto_copy")
        toolbar?.hide(0)
        openToolbar()
    }

    private var magnifier: Magnifier? = null

    private fun magnify(x: Float, y: Float) {
        val m = magnifier ?: Magnifier.Builder(view).setInitialZoom(1.4f).build().also { magnifier = it }
        val r = Rect().also { val at = view.cellAt(x, y); view.cellRect(at.col.toInt(), at.row, it) }
        m.show(x.coerceIn(0f, view.width.toFloat()), r.exactCenterY().coerceIn(0f, view.height.toFloat()))
    }

    private val handlePaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val handlePath = Path()
    private val cell = Rect()
    private val radius = 9 * density

    /** Where a handle points: a corner of its cell, at the bottom. */
    private fun spotOf(h: Handle): Pair<Float, Float> {
        val f = view.frame
        if (h == Handle.START) {
            view.cellRect(f.selectionStartCol, f.selectionStartRow, cell)
            return cell.left.toFloat() to cell.bottom.toFloat()
        }
        view.cellRect(f.selectionEndCol, f.selectionEndRow, cell)
        return cell.right.toFloat() to cell.bottom.toFloat()
    }

    private fun handleAt(x: Float, y: Float): Handle? {
        val f = view.frame
        if (!f.valid || !f.hasSelection || !byTouch) return null
        val reach = 24 * density
        return Handle.entries.filter { shown(it) }.map { h ->
            val (hx, hy) = spotOf(h)
            val side = if (h == Handle.START) -radius else radius
            h to hypot(x - hx - side, y - hy - radius)
        }.filter { it.second < reach }.minByOrNull { it.second }?.first
    }

    private fun shown(h: Handle): Boolean {
        val row = if (h == Handle.START) view.frame.selectionStartRow else view.frame.selectionEndRow
        return row in 0 until view.rows
    }

    /** Selected with a finger; a mouse needs no handles. */
    private var byTouch = true

    fun draw(canvas: Canvas, list: DisplayList) {
        if (list.hasSelection && byTouch) {
            handlePaint.color = options.accent
            for (h in Handle.entries) {
                if (!shown(h)) continue
                val (x, y) = spotOf(h)
                val dx = if (h == Handle.START) -radius else radius
                handlePath.rewind()
                handlePath.addCircle(x + dx, y + radius, radius, Path.Direction.CW)
                if (h == Handle.START) handlePath.addRect(x - radius, y, x, y + radius, Path.Direction.CW) else handlePath.addRect(x, y, x + radius, y + radius, Path.Direction.CW)
                canvas.drawPath(handlePath, handlePaint)
            }
        }
    }

    // ---- the bar with Copy and so on ----

    private var toolbar: ActionMode? = null
    private val pointed = Rect()
    private var forSelection = false

    private fun openToolbar() {
        forSelection = view.frame.valid && pane?.selection() != null
        val open = toolbar
        if (open != null) {
            open.invalidate()
            open.invalidateContentRect()
            return
        }
        toolbar = view.startActionMode(callback, ActionMode.TYPE_FLOATING)
    }

    private fun closeToolbar() {
        toolbar?.finish()
        toolbar = null
    }

    fun selectionGone() {
        if (forSelection && toolbar != null) view.post { closeToolbar() }
    }

    fun selectionMoved() {
        if (toolbar != null) view.post { toolbar?.invalidateContentRect() }
    }

    private val callback = object : ActionMode.Callback2() {
        override fun onCreateActionMode(mode: ActionMode, menu: Menu) = true

        override fun onPrepareActionMode(mode: ActionMode, menu: Menu): Boolean {
            menu.clear()
            val add = { id: Int, label: Int -> menu.add(Menu.NONE, id, menu.size(), label).setShowAsAction(MenuItem.SHOW_AS_ACTION_IF_ROOM) }
            if (forSelection) add(COPY, android.R.string.copy)
            add(PASTE, android.R.string.paste)
            add(ALL, android.R.string.selectAll)
            if (forSelection) {
                add(FIND, R.string.terminal_find)
                add(SHARE, R.string.terminal_share)
            }
            add(MORE, R.string.terminal_more)
            return true
        }

        override fun onActionItemClicked(mode: ActionMode, item: MenuItem): Boolean {
            when (item.itemId) {
                COPY -> view.host?.onAction("copy")
                PASTE -> view.host?.onAction("paste")
                ALL -> {
                    pane?.selectAll()
                    openToolbar()
                    return true
                }
                FIND -> view.host?.onAction("find_selection")
                SHARE -> view.host?.onAction("share_selection")
                MORE -> view.host?.onMenu(view.width / 2f, view.height / 2f)
            }
            mode.finish()
            return true
        }

        override fun onDestroyActionMode(mode: ActionMode) {
            toolbar = null
        }

        @SuppressLint("CheckResult")
        override fun onGetContentRect(mode: ActionMode, v: View, out: Rect) {
            val f = view.frame
            if (!forSelection || !f.valid || !f.hasSelection) {
                out.set(pointed)
                return
            }
            view.cellRect(f.selectionStartCol, f.selectionStartRow, out)
            view.cellRect(f.selectionEndCol, f.selectionEndRow, cell)
            if (f.selectionStartRow != f.selectionEndRow) out.set(0, out.top, view.width, cell.bottom) else out.union(cell)
            out.bottom += (radius * 2).toInt()
            // Scrolled out of view, it stays outside, and Android hides the bar.
            out.intersect(0, 0, view.width, view.height)
        }
    }

    // ---- mouse and trackpad ----

    var hovering = false
        private set
    private var held = MouseKey.NONE
    private var wheel = 0f

    private fun onMouse(e: MotionEvent): Boolean {
        val at = view.cellAt(e.x, e.y)
        val mods = modsOf(e.metaState)
        // Two fingers on a trackpad come as a drag without a button.
        val swipe = Build.VERSION.SDK_INT >= 34 && e.classification == MotionEvent.CLASSIFICATION_TWO_FINGER_SWIPE
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                byTouch = false
                view.host?.onTouched()
                stopFling()
                paneChanged()
                if (view.host?.takesFocus() != false) view.requestFocus()
                lastX = e.x
                lastY = e.y
                dragX = e.x
                dragY = e.y
                if (swipe) {
                    doing = Doing.SCROLLING
                    return true
                }
                mouseDown(e, at, mods)
            }
            MotionEvent.ACTION_MOVE -> when (doing) {
                Doing.SCROLLING -> {
                    scroll((e.y - lastY) * options.touchpadSpeed / 100f, e)
                    lastX = e.x
                    lastY = e.y
                }
                Doing.MOUSE_PROGRAM -> pane?.mouse(held, MousePhase.MOVE, view.clamped(at), mods)
                Doing.MOUSE_SELECT -> dragMouse(e)
                else -> {}
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                if (doing == Doing.MOUSE_PROGRAM) pane?.mouse(held, MousePhase.RELEASE, view.clamped(at), mods)
                if (doing == Doing.SCROLLING) settle()
                if (doing == Doing.MOUSE_SELECT && options.autoCopy && pane?.selection() != null) view.host?.onAction("auto_copy")
                scrolling = 0
                doing = Doing.NOTHING
                held = MouseKey.NONE
            }
        }
        return true
    }

    private fun mouseDown(e: MotionEvent, at: CellPos, mods: KeyMods) {
        held = when {
            e.isButtonPressed(MotionEvent.BUTTON_SECONDARY) -> MouseKey.RIGHT
            e.isButtonPressed(MotionEvent.BUTTON_TERTIARY) -> MouseKey.MIDDLE
            else -> MouseKey.LEFT
        }
        // Shift keeps the mouse for goatty, as on the desktop.
        val program = usesMouse && !mods.shift
        val opens = options.linkMouse == LinkMouse.CLICK && !program || options.linkMouse != LinkMouse.OFF && mods.ctrl
        if (held == MouseKey.LEFT && opens && pane?.linkMarks(at)?.isNotEmpty() == true) {
            view.host?.onLink(at)
            return
        }
        if (held == MouseKey.RIGHT && (!program || options.menuClick == MenuClick.ALWAYS)) {
            menu(e.x, e.y, false)
            return
        }
        if (program) {
            doing = Doing.MOUSE_PROGRAM
            pane?.mouse(held, MousePhase.PRESS, view.clamped(at), mods)
            return
        }
        if (held == MouseKey.MIDDLE) {
            if (options.middleClickPastes) view.host?.onAction("paste")
            return
        }
        val near = hypot(e.x - tapX, e.y - tapY) < config.scaledDoubleTapSlop
        taps = if (near && e.eventTime - lastTap < ViewConfiguration.getDoubleTapTimeout()) taps + 1 else 1
        lastTap = e.eventTime
        tapX = e.x
        tapY = e.y
        when (taps) {
            1 -> pane?.clearSelection()
            2 -> pane?.select(view.clamped(at), Granularity.WORD)
            else -> pane?.select(view.clamped(at), Granularity.LINE)
        }
        doing = Doing.MOUSE_SELECT
    }

    private fun dragMouse(e: MotionEvent) {
        if (pane?.selection() == null) {
            if (hypot(e.x - tapX, e.y - tapY) < 3 * density) return
            pane?.select(view.clamped(view.cellAt(tapX, tapY)), Granularity.CHARACTER)
        }
        dragX = e.x
        dragY = e.y
        updateSelection()
        val next = when {
            e.y < 0 -> 1
            e.y > view.height -> -1
            else -> 0
        }
        if (next != 0 && scrolling == 0) view.postDelayed(edge, EDGE_STEP)
        scrolling = next
    }

    fun onGeneric(e: MotionEvent): Boolean {
        if (e.actionMasked != MotionEvent.ACTION_SCROLL || pane == null) return false
        paneChanged()
        val steps = e.getAxisValue(MotionEvent.AXIS_VSCROLL)
        // A mouse has whole notches, a trackpad parts of one.
        val speed = if (steps == steps.roundToInt().toFloat()) options.scrollLines.toFloat() else options.scrollLines * options.touchpadSpeed / 100f
        wheel += steps * speed
        val lines = wheel.toInt()
        wheel -= lines
        if (lines != 0) {
            stopFling()
            if (pane?.scrollAt(lines, view.clamped(view.cellAt(e.x, e.y)), modsOf(e.metaState)) is Scrolled.History) view.align()
        }
        return true
    }

    fun onHover(e: MotionEvent): Boolean {
        if (!e.isFromSource(InputDevice.SOURCE_MOUSE)) return false
        val p = pane ?: return false
        hovering = e.actionMasked != MotionEvent.ACTION_HOVER_EXIT
        val at = view.cellAt(e.x, e.y)
        val mods = modsOf(e.metaState)
        val opens = options.linkMouse == LinkMouse.CLICK || options.linkMouse == LinkMouse.CTRL_CLICK && mods.ctrl
        view.marks = if (hovering && opens) p.linkMarks(at) else emptyList()
        view.pointerIcon = PointerIcon.getSystemIcon(view.context, if (view.marks.isNotEmpty()) PointerIcon.TYPE_HAND else PointerIcon.TYPE_TEXT)
        if (usesMouse && hovering && e.actionMasked == MotionEvent.ACTION_HOVER_MOVE) p.mouse(MouseKey.NONE, MousePhase.MOVE, view.clamped(at), mods)
        return true
    }

    private companion object {
        const val EDGE_STEP = 45L
        const val COPY = 1
        const val PASTE = 2
        const val ALL = 3
        const val FIND = 4
        const val SHARE = 5
        const val MORE = 6
    }
}
