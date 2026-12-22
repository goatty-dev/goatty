package dev.goatty.mobile.ui.terminal

import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.os.Build
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import dev.goatty.mobile.core.CellPos
import dev.goatty.mobile.core.FoundLink
import dev.goatty.mobile.core.InputMode
import dev.goatty.mobile.core.Jumped
import dev.goatty.mobile.core.KeyAction
import dev.goatty.mobile.core.KeyInput
import dev.goatty.mobile.core.LineAction
import dev.goatty.mobile.core.LinkTap
import dev.goatty.mobile.core.LinkTarget
import dev.goatty.mobile.core.ModifierState
import dev.goatty.mobile.core.PaneView
import dev.goatty.mobile.core.PasteWarning
import dev.goatty.mobile.core.Pasted
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.terminal.TerminalHost
import dev.goatty.mobile.terminal.TerminalSource
import dev.goatty.mobile.terminal.TerminalStatus
import dev.goatty.mobile.terminal.TerminalView
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.copy
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** What lies over the terminal. */
sealed interface Sheet {
    data object Menu : Sheet
    data object Sessions : Sheet
    data class Link(val link: FoundLink) : Sheet
    data class Paste(val text: String, val warnings: List<PasteWarning>) : Sheet
    data object End : Sheet
}

/** The terminal on screen, and everything its surroundings can do with it. */
class TerminalState(val app: AppState, private val context: Context) : TerminalHost {
    var view: TerminalView? = null
    var pane: TerminalSource? = null
    var id = 0uL

    var status by mutableStateOf<TerminalStatus?>(null)
    var sheet by mutableStateOf<Sheet?>(null)
    var composer by mutableStateOf(false)

    /** Taps and drags go to programs that use the mouse, not to the text. */
    var touchProgram by mutableStateOf(true)

    /** The text size while it changes; 0: not now. */
    var sizing by mutableFloatStateOf(0f)
    var keyboardShown = false

    private val settings get() = app.core.settings.value
    private val paneView: PaneView? get() = app.core.panes.value.find { it.id == id }

    fun show(next: TerminalSource, number: ULong) {
        if (id == number && pane === next) return
        id = number
        pane = next
        status = null
        sheet = null
        composer = false
        touchProgram = true
        app.core.app.clearModifiers()
        app.core.reread(Topic.MODIFIERS)
    }

    // ---- TerminalHost ----

    override fun onTap() {
        if (settings.inputMode == InputMode.COMPOSER) composer = true else view?.showKeyboard()
    }

    override fun onLink(at: CellPos) {
        if (settings.linkTap == LinkTap.OFF) return onTap()
        val pane = pane ?: return
        app.run(
            { pane.linkAt(at) },
            done = { link ->
                val target = link?.target
                when {
                    link == null -> onTap()
                    settings.linkTap == LinkTap.OPEN && target is LinkTarget.Web -> open(target.url)
                    else -> sheet = Sheet.Link(link)
                }
            },
        )
    }

    override fun onMenu(x: Float, y: Float) {
        sheet = Sheet.Menu
    }

    override fun shortcut(key: KeyInput): String? = app.core.app.shortcut(key)

    override fun onTextSize(size: Float, done: Boolean) {
        val new = size.coerceIn(MIN_SIZE, MAX_SIZE)
        sizing = new
        if (done) keepSize(new)
    }

    /** Saved, and the size's sign goes away after a moment. */
    private fun keepSize(new: Float) {
        app.run({ app.core.change { it.copy(fontSize = new) } })
        app.scope.launch {
            delay(900)
            if (sizing == new) sizing = 0f
        }
    }

    override fun onSwipe(direction: Int): Boolean {
        val panes = app.core.panes.value
        val next = panes.getOrNull(panes.indexOfFirst { it.id == id } + direction) ?: return false
        app.go(Screen.Terminal(next.id))
        return true
    }

    override fun onStatus(status: TerminalStatus) {
        this.status = status
        view?.cellSize()?.let { app.lastSize = it }
    }

    override fun onRefused() = app.say("Not connected. What you type now would be lost.")

    override fun modifierHeld(): Boolean =
        app.core.app.modifiers().run { listOf(ctrl, alt, shift, logo).any { it != ModifierState.OFF } }

    override fun takeCtrl(): Boolean {
        if (app.core.app.modifiers().ctrl == ModifierState.OFF) return false
        app.core.app.clearModifiers()
        app.core.reread(Topic.MODIFIERS)
        return true
    }

    // ---- actions ----

    override fun onAction(action: String): Boolean {
        val pane = pane ?: return false
        when (action) {
            "paste" -> paste()
            "copy" -> copySelection(settings.clearAfterCopy)
            "auto_copy" -> copySelection(false)
            "copy_or_interrupt" -> {
                if (pane.selection() == null) return false
                copySelection(true)
            }
            "select_all" -> pane.selectAll()
            "find" -> output(false, "")
            "find_selection" -> output(false, pane.selectionText()?.lineSequence()?.first()?.trim().orEmpty())
            "share_selection" -> pane.selectionText()?.let { context.share(it) }
            "view_last_output" -> output(true, null)
            "copy_last_output" -> copyLastOutput()
            "previous_prompt" -> jump(true)
            "next_prompt" -> jump(false)
            "scroll_to_bottom" -> view?.scrollToBottom()
            "scroll_page_up" -> page(1)
            "scroll_page_down" -> page(-1)
            "clear_command_line" -> edit(LineAction.CLEAR)
            "clear_screen" -> edit(LineAction.CLEAR_SCREEN)
            "clear_all" -> edit(LineAction.CLEAR_ALL)
            "toggle_sudo" -> edit(LineAction.TOGGLE_SUDO)
            "edit_command_line" -> edit(LineAction.OPEN_EDITOR)
            "copy_command_line" -> {
                app.scope.launch {
                    val line = askCommandLine() ?: return@launch
                    context.copy(line)
                    copied()
                }
            }
            "increase_font_size" -> resizeText(1f)
            "decrease_font_size" -> resizeText(-1f)
            "reset_font_size" -> {
                sizing = DEFAULT_SIZE
                keepSize(DEFAULT_SIZE)
            }
            "volume_up", "volume_down" -> {
                if (!settings.volumeKeysResize) return false
                resizeText(if (action == "volume_up") 1f else -1f)
            }
            "toggle_keyboard" -> if (keyboardShown) view?.hideKeyboard() else view?.showKeyboard()
            "composer" -> composer = !composer
            "context_menu" -> sheet = Sheet.Menu
            "list_sessions" -> sheet = Sheet.Sessions
            "new_tab" -> newShell()
            "next_tab" -> onSwipe(1) || first(0)
            "previous_tab" -> onSwipe(-1) || first(app.core.panes.value.lastIndex)
            "close_pane", "close_tab" -> sheet = Sheet.End
            "open_settings" -> app.go(Screen.Settings)
            "connect_to_host" -> app.goTo(Screen.Hosts)
            else -> return false
        }
        return true
    }

    private fun first(index: Int): Boolean {
        val next = app.core.panes.value.getOrNull(index) ?: return false
        app.go(Screen.Terminal(next.id))
        return true
    }

    fun newShell(sameDirectory: Boolean = true) {
        val here = paneView ?: return
        app.openPane(here.hostId, null, if (sameDirectory) here.cwd else null)
    }

    private fun output(last: Boolean, find: String?) = app.go(Screen.Output(id, last, find))

    private fun page(direction: Int) {
        val rows = status?.rows ?: return
        pane?.scrollHistory(direction * (rows - 1).coerceAtLeast(1))
    }

    private fun resizeText(by: Float) {
        val new = ((if (sizing > 0f) sizing else settings.fontSize) + by).coerceIn(MIN_SIZE, MAX_SIZE)
        sizing = new
        keepSize(new)
    }

    private fun edit(action: LineAction) {
        if (pane?.lineEdit(action) == true) {
            view?.wrote()
        } else {
            app.say("This needs goatty's shell at its prompt.")
        }
    }

    fun jump(previous: Boolean) {
        app.scope.launch {
            repeat(12) {
                when (pane?.jumpPrompt(previous)) {
                    Jumped.FETCHING -> delay(200)
                    Jumped.NO_PROMPTS -> {
                        app.say("No commands to jump to. This needs goatty's shell.")
                        return@launch
                    }
                    Jumped.END -> {
                        if (!previous) view?.scrollToBottom()
                        return@launch
                    }
                    else -> return@launch
                }
            }
        }
    }

    /** The line being typed, if goatty's shell is at its prompt. */
    suspend fun askCommandLine(): String? {
        val pane = pane ?: return null
        if (paneView?.lineEditing != true) return null
        return kotlinx.coroutines.withTimeoutOrNull(2_000) {
            // Listen first, then ask.
            val answer = kotlinx.coroutines.CompletableDeferred<String>()
            val job = launch(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) {
                app.commandLine.collect { (from, text) -> if (from == id) answer.complete(text) }
            }
            if (!pane.lineEdit(LineAction.REPORT)) answer.complete("")
            answer.await().also { job.cancel() }
        }
    }

    /** A key on the key bar. */
    fun press(action: KeyAction, repeat: Boolean) {
        if (action is KeyAction.App) {
            if (!onAction(action.action)) app.say("Nothing to do here.")
            return
        }
        if (status?.connected == false) return onRefused()
        pane?.bar(action, repeat)
        view?.wrote()
        app.core.reread(Topic.MODIFIERS)
    }

    // ---- the clipboard ----

    private fun copySelection(clear: Boolean) {
        val text = pane?.selectionText() ?: return
        context.copy(text)
        if (clear) pane?.clearSelection()
        copied()
    }

    /** What the last command wrote, without the command. */
    private fun copyLastOutput() {
        val number = id
        app.run(
            {
                val out = app.core.app.pane(number)?.output()
                val last = out?.lastCommand()?.let { out.commands().getOrNull(it.toInt()) }
                last?.let { out.text(it.outputStart, it.outputEnd) }?.trimEnd()
            },
            done = { text ->
                if (text.isNullOrEmpty()) {
                    app.say("There's no output to copy.")
                } else {
                    context.copy(text)
                    val lines = text.count { it == '\n' } + 1
                    app.say(if (lines == 1) "Copied 1 line" else "Copied $lines lines")
                }
            },
        )
    }

    /** Newer phones show what was copied themselves. */
    private fun copied() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) app.say("Copied")
    }

    fun paste() {
        val clip = context.getSystemService(ClipboardManager::class.java)
        val item = clip.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)
        val text = item?.coerceToText(context)?.toString().orEmpty()
        if (text.isEmpty() || clip.primaryClipDescription?.hasMimeType("image/*") == true && item?.text == null) {
            app.say("There's no text to paste.")
            return
        }
        paste(text, false)
    }

    fun paste(text: String, confirmed: Boolean) {
        when (val r = pane?.paste(text, confirmed)) {
            is Pasted.Confirm -> sheet = Sheet.Paste(text, r.warnings)
            Pasted.Sent -> view?.wrote()
            else -> {}
        }
    }

    // ---- links ----

    fun open(url: String) {
        runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, android.net.Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
            .onFailure { app.say("No app opens this.") }
    }

    /** Sheets and dialogs take the focus: hardware keys go to the terminal again. */
    fun closeSheet() {
        sheet = null
        view?.requestFocus()
    }

    companion object {
        const val MIN_SIZE = 6f
        const val MAX_SIZE = 48f
        const val DEFAULT_SIZE = 12f
    }
}

fun Context.share(text: String) {
    val send = Intent(Intent.ACTION_SEND).setType(ClipDescription.MIMETYPE_TEXT_PLAIN).putExtra(Intent.EXTRA_TEXT, text)
    runCatching { startActivity(Intent.createChooser(send, null).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
}
