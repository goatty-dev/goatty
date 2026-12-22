package dev.goatty.mobile.terminal

import android.content.Context
import android.graphics.Rect
import android.os.Bundle
import android.view.MotionEvent
import android.view.View
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityManager
import android.view.accessibility.AccessibilityNodeInfo
import android.view.accessibility.AccessibilityNodeProvider

/**
 * The terminal for screen readers: a node per line on screen, and new output
 * read out in batches rather than character by character.
 */
internal class RowAccess(private val view: TerminalView) : AccessibilityNodeProvider() {
    private val manager = view.context.getSystemService(Context.ACCESSIBILITY_SERVICE) as AccessibilityManager
    private var lines: List<String> = emptyList()
    private var spoken: List<String> = emptyList()
    private var focused = NONE
    private var hovered = NONE
    private var waiting = false

    private val on get() = manager.isEnabled && manager.isTouchExplorationEnabled

    fun reset() {
        lines = emptyList()
        spoken = emptyList()
        focused = NONE
    }

    fun stop() {
        view.removeCallbacks(announce)
        waiting = false
    }

    /** The screen may have changed. */
    fun changed() {
        if (!on || waiting) return
        waiting = true
        view.postDelayed(announce, BATCH)
    }

    private val announce = Runnable {
        waiting = false
        if (!on) return@Runnable
        refresh()
        val fresh = newLines(spoken, lines)
        spoken = lines
        view.sendAccessibilityEvent(AccessibilityEvent.TYPE_WINDOW_CONTENT_CHANGED)
        if (fresh.isNotEmpty() && view.hasWindowFocus()) {
            @Suppress("DEPRECATION")
            view.announceForAccessibility(fresh.takeLast(MOST).joinToString("\n"))
        }
    }

    private fun refresh() {
        lines = view.source?.screenText().orEmpty()
    }

    override fun createAccessibilityNodeInfo(id: Int): AccessibilityNodeInfo? {
        if (id == HOST_VIEW_ID) {
            refresh()
            @Suppress("DEPRECATION") val node = AccessibilityNodeInfo.obtain(view)
            view.onInitializeAccessibilityNodeInfo(node)
            node.className = "android.widget.EditText"
            node.contentDescription = view.context.getString(R.string.terminal_name)
            lines.forEachIndexed { i, line -> if (line.isNotBlank()) node.addChild(view, i) }
            node.isScrollable = true
            node.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_BACKWARD)
            node.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_FORWARD)
            return node
        }
        val line = lines.getOrNull(id) ?: return null
        @Suppress("DEPRECATION") val node = AccessibilityNodeInfo.obtain(view, id)
        node.packageName = view.context.packageName
        node.className = "android.widget.TextView"
        node.setParent(view)
        node.text = line
        node.isVisibleToUser = true
        node.isImportantForAccessibility = true
        node.isEnabled = true
        val r = Rect()
        view.cellRect(0, id, r)
        r.right = view.width
        @Suppress("DEPRECATION") node.setBoundsInParent(r)
        val at = IntArray(2).also(view::getLocationOnScreen)
        r.offset(at[0], at[1])
        node.setBoundsInScreen(r)
        node.isAccessibilityFocused = focused == id
        node.addAction(
            if (focused == id) AccessibilityNodeInfo.AccessibilityAction.ACTION_CLEAR_ACCESSIBILITY_FOCUS
            else AccessibilityNodeInfo.AccessibilityAction.ACTION_ACCESSIBILITY_FOCUS,
        )
        node.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_CLICK)
        node.isClickable = true
        return node
    }

    override fun performAction(id: Int, action: Int, arguments: Bundle?): Boolean {
        when (action) {
            AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS -> {
                focused = id
                send(id, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUSED)
            }
            AccessibilityNodeInfo.ACTION_CLEAR_ACCESSIBILITY_FOCUS -> {
                focused = NONE
                send(id, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED)
            }
            AccessibilityNodeInfo.ACTION_CLICK -> view.host?.onTap()
            AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD -> view.source?.scrollHistory(maxOf(1, view.rows - 1))
            AccessibilityNodeInfo.ACTION_SCROLL_FORWARD -> view.source?.scrollHistory(-maxOf(1, view.rows - 1))
            else -> return id == HOST_VIEW_ID && view.performAccessibilityAction(action, arguments)
        }
        view.invalidate()
        return true
    }

    /** A finger exploring the screen reads the line under it. */
    fun hover(e: MotionEvent): Boolean {
        if (!on || e.isFromSource(android.view.InputDevice.SOURCE_MOUSE)) return false
        val id = if (e.actionMasked == MotionEvent.ACTION_HOVER_EXIT) NONE else view.cellAt(e.x, e.y).row
        if (id != hovered) {
            if (lines.getOrNull(id) != null) send(id, AccessibilityEvent.TYPE_VIEW_HOVER_ENTER)
            if (lines.getOrNull(hovered) != null) send(hovered, AccessibilityEvent.TYPE_VIEW_HOVER_EXIT)
            hovered = id
        }
        return true
    }

    private fun send(id: Int, type: Int) {
        if (!manager.isEnabled) return
        @Suppress("DEPRECATION") val e = AccessibilityEvent.obtain(type)
        e.packageName = view.context.packageName
        if (id == HOST_VIEW_ID) e.setSource(view) else {
            e.setSource(view, id)
            lines.getOrNull(id)?.let { e.text.add(it) }
        }
        view.parent?.requestSendAccessibilityEvent(view, e)
    }

    companion object {
        private const val NONE = Int.MIN_VALUE
        private const val BATCH = 700L
        private const val MOST = 12

        /** Lines of [now] that weren't on screen [before], scrolling aside. */
        fun newLines(before: List<String>, now: List<String>): List<String> {
            val known = before.groupingBy { it }.eachCount().toMutableMap()
            return now.filter { line ->
                val n = known[line] ?: 0
                if (n > 0) known[line] = n - 1
                n == 0 && line.isNotBlank()
            }
        }
    }
}
