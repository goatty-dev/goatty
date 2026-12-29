package dev.goatty.mobile.terminal

import android.os.Build
import android.os.Bundle
import android.text.InputType
import android.view.KeyEvent
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.CompletionInfo
import android.view.inputmethod.CorrectionInfo
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.ExtractedText
import android.view.inputmethod.ExtractedTextRequest
import android.view.inputmethod.InputConnection
import android.view.inputmethod.SurroundingText
import android.view.inputmethod.TextAttribute

/** Keeps what the keyboard app does in [shadow]. */
internal class TerminalConnection(private val view: TerminalView, private val shadow: ImeShadow) : BaseInputConnection(view, true) {
    private var batch = 0

    private inline fun edit(change: ImeShadow.() -> Unit): Boolean {
        shadow.change()
        if (batch == 0) view.imeChanged()
        return true
    }

    override fun beginBatchEdit(): Boolean {
        batch++
        return true
    }

    override fun endBatchEdit(): Boolean {
        if (batch > 0 && --batch == 0) view.imeChanged()
        return batch > 0
    }

    override fun closeConnection() {
        batch = 0
        shadow.finishComposing()
        view.imeChanged()
        super.closeConnection()
    }

    override fun commitText(text: CharSequence, newCursorPosition: Int): Boolean {
        if (!isPasted(text)) return edit { commit(text, newCursorPosition) }
        // It takes the place of what's being composed.
        shadow.commit("")
        view.imeChanged()
        view.imePaste(text.toString())
        return true
    }

    override fun setComposingText(text: CharSequence, newCursorPosition: Int) = edit { compose(text, newCursorPosition) }

    override fun setComposingRegion(start: Int, end: Int) = edit { composeRegion(start, end) }

    override fun finishComposingText() = edit { finishComposing() }

    override fun deleteSurroundingText(beforeLength: Int, afterLength: Int) = edit { delete(beforeLength, afterLength) }

    override fun deleteSurroundingTextInCodePoints(beforeLength: Int, afterLength: Int) = edit { deleteCodePoints(beforeLength, afterLength) }

    override fun setSelection(start: Int, end: Int) = edit { select(start, end) }

    override fun replaceText(start: Int, end: Int, text: CharSequence, newCursorPosition: Int, textAttribute: TextAttribute?) =
        edit { replaceRange(start, end, text) }

    override fun commitCompletion(text: CompletionInfo?): Boolean = text?.text?.let { commitText(it, 1) } ?: false

    override fun commitCorrection(correctionInfo: CorrectionInfo?) = true

    override fun getTextBeforeCursor(length: Int, flags: Int): CharSequence = shadow.before(length)

    override fun getTextAfterCursor(length: Int, flags: Int): CharSequence = shadow.after(length)

    override fun getSelectedText(flags: Int): CharSequence? = shadow.selected().ifEmpty { null }

    override fun getSurroundingText(beforeLength: Int, afterLength: Int, flags: Int): SurroundingText? {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return null
        val before = shadow.before(beforeLength)
        val selected = shadow.selected()
        val text = before + selected + shadow.after(afterLength)
        return SurroundingText(text, before.length, before.length + selected.length, shadow.selectionStart - before.length)
    }

    override fun getCursorCapsMode(reqModes: Int) = 0

    override fun getExtractedText(request: ExtractedTextRequest?, flags: Int) = ExtractedText().apply {
        text = shadow.all()
        selectionStart = shadow.selectionStart
        selectionEnd = shadow.selectionEnd
        startOffset = 0
        partialStartOffset = -1
        partialEndOffset = -1
    }

    override fun requestCursorUpdates(cursorUpdateMode: Int): Boolean {
        view.cursorUpdates(
            now = cursorUpdateMode and InputConnection.CURSOR_UPDATE_IMMEDIATE != 0,
            always = cursorUpdateMode and InputConnection.CURSOR_UPDATE_MONITOR != 0,
        )
        return true
    }

    override fun performEditorAction(actionCode: Int): Boolean {
        view.pressEnter()
        return true
    }

    override fun performContextMenuAction(id: Int): Boolean {
        val action = when (id) {
            android.R.id.paste, android.R.id.pasteAsPlainText -> "paste"
            android.R.id.copy -> "copy"
            android.R.id.selectAll -> "select_all"
            else -> return false
        }
        view.host?.onAction(action)
        return true
    }

    override fun performPrivateCommand(action: String?, data: Bundle?) = false

    override fun sendKeyEvent(event: KeyEvent): Boolean {
        view.imeKey(event)
        return true
    }

    companion object {
        /** Nobody types a line break or a tab together with text: it's from the keyboard's clipboard. */
        fun isPasted(text: CharSequence) = text.any { it.isISOControl() } && text.any { !it.isISOControl() }

        fun describe(info: EditorInfo, composing: Boolean, incognito: Boolean) {
            info.inputType = if (composing) {
                InputType.TYPE_CLASS_TEXT
            } else {
                // The one variation keyboards neither correct nor learn from.
                InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
            }
            info.imeOptions = EditorInfo.IME_ACTION_NONE or EditorInfo.IME_FLAG_NO_ENTER_ACTION or EditorInfo.IME_FLAG_NO_FULLSCREEN or
                EditorInfo.IME_FLAG_NO_EXTRACT_UI
            // Gboard's incognito mode: it neither keeps nor offers what was copied.
            if (incognito) info.imeOptions = info.imeOptions or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
        }
    }
}
