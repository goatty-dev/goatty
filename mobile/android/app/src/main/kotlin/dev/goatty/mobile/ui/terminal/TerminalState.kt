package dev.goatty.mobile.ui.terminal

import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.SystemClock
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import dev.goatty.mobile.core.BarKey
import dev.goatty.mobile.core.CellPos
import dev.goatty.mobile.core.Filling
import dev.goatty.mobile.core.FoundLink
import dev.goatty.mobile.core.InputMode
import dev.goatty.mobile.core.Jumped
import dev.goatty.mobile.core.KeyAction
import dev.goatty.mobile.core.KeyInput
import dev.goatty.mobile.core.KeyRow
import dev.goatty.mobile.core.LineAction
import dev.goatty.mobile.core.LinkTap
import dev.goatty.mobile.core.LinkTarget
import dev.goatty.mobile.core.ModifierState
import dev.goatty.mobile.core.PaneSpot
import dev.goatty.mobile.core.PaneView
import dev.goatty.mobile.core.PasteWarning
import dev.goatty.mobile.core.Pasted
import dev.goatty.mobile.core.Placed
import dev.goatty.mobile.core.TabLook
import dev.goatty.mobile.core.TabView
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.core.WorkspaceAction
import dev.goatty.mobile.core.WorkspaceView
import dev.goatty.mobile.core.workspaceAction
import dev.goatty.mobile.terminal.TerminalHost
import dev.goatty.mobile.terminal.TerminalSource
import dev.goatty.mobile.terminal.TerminalStatus
import dev.goatty.mobile.terminal.TerminalView
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Asking
import dev.goatty.mobile.ui.SCHEME
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.copy
import dev.goatty.mobile.ui.follow
import dev.goatty.mobile.ui.front
import dev.goatty.mobile.ui.hosts.computerOf
import dev.goatty.mobile.ui.label
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** What lies over the terminal. */
sealed interface Sheet {
    data object Menu : Sheet

    /** The panes of the tab in front, and what can be done with them. */
    data object Panes : Sheet

    /** What can be done with one tab. */
    data class Tab(val id: ULong) : Sheet
    data class Rename(val id: ULong) : Sheet

    /** Pick the tab to bring into this one, or the one the pane in front goes to. */
    data class PickTab(val merge: Boolean) : Sheet
    data class Link(val link: FoundLink) : Sheet
    data class Paste(val text: String, val warnings: List<PasteWarning>) : Sheet

    /** A command that can't be typed now: [program] would get it. */
    data class Busy(val program: String, val line: String) : Sheet

    /** Something still runs in what is about to be closed. */
    data class Close(val name: String, val close: List<WorkspaceAction>, val detach: List<WorkspaceAction>) : Sheet
}

/** What's in the key bar's place to put a command together. */
sealed interface Picking {
    data object Snippets : Picking

    /** The blanks of one. [back]: it was picked from the list. */
    class Fill(val filling: Filling, val back: Boolean) : Picking
}

/** One pane's place on screen: the view stays there while the panes in it change. */
class TermSlot(private val term: TerminalState) : TerminalHost {
    var view: TerminalView? = null
    var source: TerminalSource? = null
        private set
    var pane = 0uL
        private set
    var host = ""
        private set
    var session = 0uL
        private set
    private var tab = 0uL

    var status by mutableStateOf<TerminalStatus?>(null)
        private set

    fun show(next: TerminalSource?, number: ULong, spot: PaneSpot, inTab: ULong) {
        host = spot.hostId
        session = spot.session
        tab = inTab
        if (source === next) return
        pane = number
        source = next
        status = null
    }

    override fun onTouched() = term.touched(this, tab)
    override fun onTap() = term.tapped()
    override fun takesFocus() = term.picking == null
    override fun onLink(at: CellPos) = term.link(at)
    override fun onMenu(x: Float, y: Float) {
        term.sheet = Sheet.Menu
    }

    override fun onAction(action: String): Boolean = term.onAction(action)
    override fun onPaste(text: String) = term.paste(text, false)
    override fun shortcut(key: KeyInput): String? = term.app.core.app.shortcut(key)
    override fun onTextSize(size: Float, done: Boolean) = term.textSize(size, done)
    override fun onSwipe(dx: Float) = term.swipe(dx)
    override fun onSwiped(velocity: Float?) = term.swiped(velocity)
    override fun onStatus(status: TerminalStatus) {
        this.status = status
    }

    override fun onRefused() = term.refused(this)
    override fun modifierHeld(): Boolean = term.modifierHeld()
    override fun takeCtrl(): Boolean = term.takeCtrl()
}

/** The terminals on screen, and everything their surroundings can do with them. */
class TerminalState(val app: AppState, private val context: Context) {
    /** Those on screen, by their place. The first one always is. */
    val surfaces = mutableListOf(TermSlot(this))

    /** The one in use. */
    var focused by mutableStateOf(surfaces[0])
        private set

    val view get() = focused.view
    val pane get() = focused.source
    val id get() = focused.pane
    val status get() = focused.status

    var sheet by mutableStateOf<Sheet?>(null)
    var composer by mutableStateOf(false)
    var picking by mutableStateOf<Picking?>(null)
        private set

    /** The keyboard was open before something took the key bar's place. */
    private var wasTyping = false

    /** Taps and drags go to programs that use the mouse, not to the text. */
    var touchProgram by mutableStateOf(true)

    /** The text size while it changes; 0: not now. */
    var sizing by mutableFloatStateOf(0f)
    var keyboardShown = false

    /** Tabs of these hosts are folded away in the tab bar. */
    val folded = mutableStateListOf<String>()

    private val settings get() = app.core.settings.value
    private val paneView: PaneView? get() = app.core.panes.value.find { it.id == id }
    private val workspace: WorkspaceView? get() = app.core.workspace.value
    private val tab: TabView? get() = workspace?.run { tabs.find { it.id == active } }

    fun surface(slot: Int): TermSlot {
        while (surfaces.size <= slot) surfaces.add(TermSlot(this))
        return surfaces[slot]
    }

    /** What's typed goes to [session] of [host] from now on. */
    fun focus(host: String, session: ULong) {
        val next = surfaces.find { it.host == host && it.session == session && it.view != null } ?: return
        focused = next
        next.view?.let { if (!it.isFocused && !composer) it.requestFocus() }
    }

    private var shown: Pair<String, ULong>? = null

    /** Another terminal is in front: what was about the last one is over. */
    fun changed(host: String, session: ULong) {
        if (shown == host to session) return
        val first = shown == null
        shown = host to session
        if (first) return
        sheet = null
        composer = false
        picking = null
        touchProgram = true
        app.core.app.clearModifiers()
        app.core.reread(Topic.MODIFIERS)
    }

    // ---- what the views report ----

    fun touched(surface: TermSlot, tab: ULong) {
        app.resuming = null
        if (focused === surface) return
        focused = surface
        surface.view?.requestFocus()
        app.act(WorkspaceAction.FocusPane(tab, surface.session))
    }

    fun tapped() {
        // The list goes when something else is touched. Blanks half filled in stay.
        if (picking != null) return if (picking == Picking.Snippets) pick(null) else Unit
        if (settings.inputMode == InputMode.COMPOSER) composer = true else view?.showKeyboard()
    }

    fun link(at: CellPos) {
        if (settings.linkTap == LinkTap.OFF) return tapped()
        val pane = pane ?: return
        app.run(
            { pane.linkAt(at) },
            done = { link ->
                val target = link?.target
                when {
                    link == null -> tapped()
                    // Ours: only shows a page, so there's nothing to ask.
                    target is LinkTarget.OtherApp && target.url.startsWith(SCHEME, ignoreCase = true) -> app.follow(target.url)
                    settings.linkTap == LinkTap.OPEN && target is LinkTarget.Web -> open(target.url)
                    else -> sheet = Sheet.Link(link)
                }
            },
        )
    }

    fun textSize(size: Float, done: Boolean) {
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

    // ---- from tab to tab ----

    val pager = Pager()

    /** Tabs' panes are next to each other, where the window has room for that. */
    var splits = false

    /** Several panes are next to each other. */
    val split get() = splits && tab.let { it != null && !it.zoomed && it.panes.size > 1 }

    /** The pane that was in use before a floating one, of each tab. */
    private val tiled = mutableMapOf<ULong, ULong>()

    /** The pane behind a floating one, or the one in front. */
    fun under(tab: TabView): PaneSpot? {
        val front = tab.front ?: return null
        if (!front.floating) return front.also { tiled[tab.id] = it.session }
        return tab.panes.filter { !it.floating }.run { find { it.session == tiled[tab.id] } ?: firstOrNull() } ?: front
    }

    fun page(tab: TabView) = Page(tab.id, if (splits && !tab.zoomed) null else under(tab)?.session)

    /** Its place in the row of all tabs and their panes. */
    fun order(page: Page): Int? {
        val tabs = workspace?.tabs.orEmpty()
        val i = tabs.indexOfFirst { it.id == page.tab }
        val pane = tabs.getOrNull(i)?.panes?.indexOfFirst { page.pane == null || it.session == page.pane } ?: return null
        return if (pane < 0) null else i * 1000 + pane
    }

    /** The pane next to this one, and after the last one the next tab. */
    private fun next(page: Page, direction: Int): Page? {
        val tabs = workspace?.tabs.orEmpty()
        val at = tabs.indexOfFirst { it.id == page.tab }
        if (at < 0) return null
        if (settings.swipePanes && page.pane != null) {
            val panes = tabs[at].panes.filter { !it.floating }
            panes.getOrNull(panes.indexOfFirst { it.session == page.pane } + direction)?.let { return Page(page.tab, it.session) }
        }
        return if (settings.swipeSessions) tabs.getOrNull(at + direction)?.let(::page) else null
    }

    fun swipe(dx: Float) = pager.drag(dx, ::next)

    fun swiped(velocity: Float?) {
        val before = pager.front
        val page = pager.release(velocity) ?: return
        val pane = page.pane
        app.act(if (pane != null && page.tab == before?.tab) WorkspaceAction.FocusPane(page.tab, pane) else WorkspaceAction.SelectTab(page.tab))
    }

    private var toldAt = 0L

    /** Every key says no; the reason comes once in a while. */
    fun refused(surface: TermSlot) {
        surface.view?.shake()
        val now = SystemClock.uptimeMillis()
        if (now - toldAt < 6_000) return
        toldAt = now
        app.say("Not connected. What you type now would be lost.")
    }

    fun modifierHeld(): Boolean =
        app.core.app.modifiers().run { listOf(ctrl, alt, shift, logo).any { it != ModifierState.OFF } }

    fun takeCtrl(): Boolean {
        if (app.core.app.modifiers().ctrl == ModifierState.OFF) return false
        app.core.app.clearModifiers()
        app.core.reread(Topic.MODIFIERS)
        return true
    }

    // ---- snippets and commands ----

    private val host get() = focused.host

    fun pick(what: Picking?) {
        if (picking == null && what != null) wasTyping = keyboardShown
        picking = what
        if (what != null) return
        // Back to where one was typing, with the keyboard if it was there.
        if (!composer) view?.run { if (wasTyping) showKeyboard() else { requestFocus(); hideKeyboard() } }
    }

    private fun snippets() {
        val host = host
        app.edit { app.core.app.loadSetup(host) }
        pick(Picking.Snippets)
    }

    /** Fill it in, or use it right away if there's nothing to. */
    fun use(from: () -> Filling) = app.run(from, done = { f ->
        if (f.fields(emptyMap()).isEmpty()) place(f, emptyMap(), !f.isSnippet()) else pick(Picking.Fill(f, picking == Picking.Snippets))
    })

    fun useSnippet(plugin: String, id: String) {
        val host = host
        use { app.core.app.fillSnippet(host, plugin, id) }
    }

    /** To the prompt, or into the text that's being written. */
    fun place(f: Filling, answers: Map<String, String>, run: Boolean) {
        if (composer && f.isSnippet() && !run) {
            val drafts = Drafts(context)
            val computer = app.core.hosts.value.computerOf(host)
            val before = drafts.load(computer, session)
            drafts.save(computer, session, listOf(before, f.line(answers)).filter { it.isNotBlank() }.joinToString(if (before.endsWith("\n")) "" else " "))
            return pick(null)
        }
        val number = id
        app.run({ f.place(number, answers, run) }, done = { placed ->
            when (placed) {
                Placed.Done -> {
                    pick(null)
                    view?.wrote()
                    app.core.reread(Topic.WORKSPACES)
                }
                is Placed.Busy -> sheet = Sheet.Busy(placed.program, placed.line)
                is Placed.Confirm -> {
                    pick(null)
                    sheet = Sheet.Paste(placed.line, placed.warnings)
                }
            }
        })
    }

    private val session get() = focused.session

    /** What's typed at the prompt becomes a new snippet. */
    fun saveTyped() {
        app.scope.launch {
            val line = askCommandLine()
            when {
                line == null -> app.say("This needs goatty's shell at its prompt.")
                line.isBlank() -> app.say("There's no typed command to save.")
                else -> {
                    app.setupHost = host
                    app.go(Screen.EditSnippet("", "", line))
                }
            }
        }
    }

    /** Put something on the key bar, among the keys behind More. */
    fun pin(label: String, action: String) = app.run({
        val core = app.core.app
        val layout = core.keyLayout()
        val key = BarKey(label, KeyAction.App(action), emptyList())
        val more = layout.more.ifEmpty { listOf(KeyRow(emptyList())) }
        if ((layout.rows + layout.more).none { r -> r.keys.any { it.action == key.action } }) core.setKeyLayout(layout.copy(more = listOf(KeyRow(more[0].keys + key)) + more.drop(1)))
        app.core.reread(Topic.SETTINGS)
    }, done = { app.say("On the key bar, under More") })

    // ---- actions ----

    /** One of the app's or goatty's actions, by name. False: there's nothing to do. */
    fun onAction(action: String): Boolean {
        if (onWorkspace(action) || app.does(action)) return true
        val pane = pane ?: return false
        if (action != "snippets" && picking == Picking.Snippets) pick(null)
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
            "snippets" -> if (picking == null) snippets() else pick(null)
            "save_command_line" -> saveTyped()
            "context_menu" -> sheet = Sheet.Menu
            "take_session_size" -> {
                pane.claimSize()
                view?.wrote()
            }
            else -> return command(action)
        }
        return true
    }

    /** One of the user's commands, a plugin's or a snippet, by its name. */
    private fun command(action: String): Boolean {
        val host = host
        when {
            action.startsWith("snippet.") -> action.removePrefix("snippet.").split('.', limit = 2).let { if (it.size == 2) useSnippet(it[0], it[1]) }
            action.startsWith("custom.") || action.startsWith("plugin.") -> use { app.core.app.fillCommand(host, action) }
            else -> return false
        }
        return true
    }

    /** What changes the workspace or how it's shown. */
    private fun onWorkspace(action: String): Boolean {
        val tab = tab ?: return false
        val several = workspace.let { it != null && it.tabs.size > 1 }
        when (action) {
            "list_sessions" -> app.go(Screen.Workspace)
            "panes" -> sheet = Sheet.Panes
            "rename_tab" -> sheet = Sheet.Rename(tab.id)
            "merge_tab" -> if (several) sheet = Sheet.PickTab(true) else app.say("There's no other tab.")
            "move_pane_to_tab" -> if (several) sheet = Sheet.PickTab(false) else app.act(WorkspaceAction.MovePane(null))
            "close_tab" -> close(tab)
            "close_pane" -> closePane()
            "close_other_tabs" -> closeOthers(tab)
            "detach_host" -> app.asking = Asking.DetachHost(tab.hostId)
            "show_only_this_host" -> {
                folded.clear()
                folded += workspace?.hosts.orEmpty().map { it.hostId } - tab.hostId
            }
            "show_all_hosts" -> folded.clear()
            "toggle_vertical_tabs" -> app.run({ app.core.change { it.copy(tabLook = if (it.tabLook == TabLook.SIDEBAR) TabLook.MODERN else TabLook.SIDEBAR) } })
            "toggle_tab_sidebar" -> app.run({ app.core.change { it.copy(sidebarCollapsed = !it.sidebarCollapsed) } })
            "reattach_detached" -> if (workspace?.detached.isNullOrEmpty()) app.say("Nothing is detached here.") else app.act(WorkspaceAction.Reattach(null))
            else -> {
                // A key that would move between panes is the program's when there's only one.
                if (action.startsWith("focus_pane_") && tab.panes.size < 2) return false
                app.act(workspaceAction(action) ?: return false)
            }
        }
        return true
    }

    /** Ends what runs in it, after asking if something does. */
    fun close(tab: TabView) = closing(app, tab) { sheet = it }

    /** [pane], or the one in use. */
    fun closePane(pane: PaneSpot? = tab?.front) {
        val focus = WorkspaceAction.FocusPane(tab?.id ?: return, pane?.session ?: return)
        closing(app, listOf(pane), pane.label(), listOf(focus, WorkspaceAction.ClosePane), listOf(focus, WorkspaceAction.DetachPane)) { sheet = it }
    }

    fun closeOthers(tab: TabView) = closingOthers(app, tab, workspace) { sheet = it }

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
        app.resuming = null
        if (action is KeyAction.App) {
            if (!onAction(action.action)) app.say("Nothing to do here.")
            return
        }
        if (status?.connected == false) return refused(focused)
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
