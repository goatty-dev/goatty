package dev.goatty.mobile.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.Host
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.ProgramIcon
import dev.goatty.mobile.core.StartView
import dev.goatty.mobile.core.Target
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.core.WorkspaceAction
import dev.goatty.mobile.core.WorkspaceView
import dev.goatty.mobile.core.search
import dev.goatty.mobile.ui.hosts.computers
import dev.goatty.mobile.ui.hosts.icon
import dev.goatty.mobile.ui.hosts.lastUsed
import dev.goatty.mobile.ui.hosts.nameAbove
import dev.goatty.mobile.ui.hosts.nameOf
import dev.goatty.mobile.ui.hosts.of
import dev.goatty.mobile.ui.hosts.route
import dev.goatty.mobile.ui.hosts.shortPath
import dev.goatty.mobile.ui.settings.settingEntries
import dev.goatty.mobile.ui.setup.action
import dev.goatty.mobile.ui.terminal.tabNames

/** Something to find, and what picking it does. */
class Entry(
    val kind: String,
    val name: String,
    val detail: String? = null,
    /** Found by these too. */
    val words: List<String> = emptyList(),
    val icon: Int = R.drawable.ic_terminal,
    val program: ProgramIcon? = null,
    /** A host's own color. */
    val tint: UInt? = null,
    /** The workspace it is, for its sign. */
    val workspace: String? = null,
    val go: () -> Unit = {},
)

/** What the search knows, with what's needed most first. */
fun entries(state: AppState, what: Finder, hosts: List<HostView>, ws: WorkspaceView?, start: StartView): List<Entry> = buildList {
    val named = { id: String -> hosts.of(id)?.let { hosts.nameOf(it.host) }.orEmpty() }
    val inTerminal = state.top == Screen.Terminal && ws != null
    if (what == Finder.EVERYTHING) {
        val names = ws?.let { tabNames(it.tabs) }.orEmpty()
        ws?.tabs?.forEachIndexed { i, t ->
            if (inTerminal && t.id == ws.active) return@forEachIndexed
            val place = listOfNotNull(named(t.hostId).takeIf { ws.hosts.size > 1 }, t.front?.cwd?.let(::shortPath)).joinToString(", ")
            add(Entry("Tab", names[i], place, t.panes.flatMap { listOfNotNull(it.title, it.process, it.cwd) } + named(t.hostId), program = t.front?.icon ?: ProgramIcon.Terminal) {
                state.act(WorkspaceAction.SelectTab(t.id))
                state.go(Screen.Terminal)
            })
        }
        for (r in start.running) add(Entry("Running", r.label(), listOfNotNull(named(r.hostId), r.cwd?.let(::shortPath)).joinToString(", "), listOfNotNull(r.process, r.cwd), program = r.icon) {
            state.open(Target.Session(r.hostId, r.session))
        })
    }
    if (what != Finder.HOSTS) for (w in start.workspaces) {
        if (what == Finder.EVERYTHING && inTerminal && w.uid == ws.uid) continue
        add(Entry("Workspace", w.name, w.hosts.joinToString(", ") { named(it.hostId) }, workspace = w.uid) { if (inTerminal) state.open(Target.Workspace(w.uid, null)) else state.look(w.uid) })
    }
    if (what == Finder.WORKSPACES) {
        add(Entry("", "New workspace", icon = R.drawable.ic_plus) { state.does("new_workspace") })
        add(Entry("", "Start screen", icon = R.drawable.ic_house) { state.goTo(Screen.Home) })
    }
    if (what != Finder.WORKSPACES) for (h in hosts.computers().sortedByDescending { hosts.lastUsed(it) }) {
        // Into the workspace that's open; the host becomes a part of it.
        add(Entry(if (what == Finder.HOSTS) "" else "New shell", hosts.nameAbove(h.host, Host::route), h.host.route, listOf("shell host ssh"), h.icon(), tint = h.color) {
            state.open(if (inTerminal) Target.AddHost(h.host.id) else Target.Shell(h.host.id, null))
        })
    }
    if (what == Finder.HOSTS) add(Entry("", "Add a host", icon = R.drawable.ic_plus) { state.go(Screen.AddHost) })
    if (what == Finder.EVERYTHING) {
        val terminal = state.terminal.takeIf { inTerminal }
        val tab = ws?.tabs?.find { it.id == ws.active }
        val host = tab?.hostId ?: state.setupHost
        val run = { action: String -> if (terminal != null) terminal.onAction(action) else state.inTerminal(action) }
        if (host != null) {
            for (c in state.core.app.commands(host, terminal?.id)) {
                add(Entry("Command", c.title, listOfNotNull(c.source, c.detail.ifBlank { null }).joinToString(", "), c.words, if (c.source == null) R.drawable.ic_play else R.drawable.ic_puzzle) { run(c.action) })
            }
            for (x in state.core.setups.value[host]?.snippets.orEmpty()) {
                if (x.enabled && x.missing.isEmpty()) add(Entry("Snippet", x.title, x.line.joinToString("") { it.text }, x.tags + x.words, R.drawable.ic_braces) { run(x.action) })
            }
        }
        for (a in ACTIONS) {
            val fits = when (a.needs) {
                Needs.NOTHING -> true
                Needs.TERMINAL -> inTerminal
                Needs.TABS -> inTerminal && (ws.tabs.size > 1 || ws.hosts.size > 1)
                Needs.PANES -> inTerminal && (tab?.panes?.size ?: 0) > 1
                Needs.WIDE -> terminal?.split == true || (inTerminal && state.pairs)
            }
            if (fits) add(Entry("", a.label, words = listOf(a.words, a.name.replace('_', ' ')), icon = a.icon) { if (terminal != null) terminal.onAction(a.name) else state.does(a.name) })
        }
        addAll(settingEntries(state, state.core.setups.value[state.setupHost]))
    }
}

@Composable
fun FinderScreen(state: AppState, what: Finder) {
    val core = state.core
    val hosts by core.hosts.collectAsStateWithLifecycle()
    val ws by core.workspace.collectAsStateWithLifecycle()
    val start by core.start.collectAsStateWithLifecycle()
    val setups by core.setups.collectAsStateWithLifecycle()
    LaunchedEffect(Unit) { core.reread(Topic.WORKSPACES) }
    // Its snippets and commands are found too, without a visit to its settings.
    val host = ws?.let { w -> w.tabs.find { it.id == w.active }?.hostId } ?: state.setupHost
    LaunchedEffect(host) { if (host != null && what == Finder.EVERYTHING) state.edit(failed = {}) { core.app.loadSetup(host) } }
    val known = setups[host]?.run { snippets.size to plugins.size }
    val close = { state.finder = null }
    BackHandler(onBack = close)
    // From when it was opened, or the list would change under the finger.
    val all = remember(what, start.workspaces.size, hosts.size, known) { entries(state, what, hosts, ws, start) }
    FinderPage(
        all,
        when (what) {
            Finder.EVERYTHING -> "Search everything"
            Finder.WORKSPACES -> "Switch workspace"
            Finder.HOSTS -> "New tab on a host"
        },
        close,
    ) {
        close()
        it.go()
    }
}

/** What fits [query], the best first. */
fun find(query: String, all: List<Entry>): List<Entry> =
    search(query.trim(), all.map { e -> (listOf(e.name) + listOfNotNull(e.detail) + e.words).filter { it.isNotBlank() }.joinToString("\n") }).map { all[it.index.toInt()] }

/** The whole screen on a phone, a box over the rest where there's room. */
@Composable
fun FinderPage(all: List<Entry>, hint: String, onClose: () -> Unit = {}, start: String = "", onPick: (Entry) -> Unit = {}) {
    val window = LocalWindow.current
    if (!window.wide) {
        Box(Modifier.fillMaxSize().background(goatty.bg.c).windowInsetsPadding(WindowInsets.safeDrawing)) { Found(all, hint, onClose, start, onPick, Modifier) }
        return
    }
    Box(Modifier.fillMaxSize().background(goatty.scrim.c).clickable(remember { MutableInteractionSource() }, null, onClickLabel = "Close", onClick = onClose).windowInsetsPadding(WindowInsets.safeDrawing), Alignment.TopCenter) {
        Box(
            Modifier.padding(top = 48.dp, start = 16.dp, end = 16.dp, bottom = 16.dp).widthIn(max = 600.dp).heightIn(max = 560.dp).clip(MaterialTheme.shapes.extraLarge).background(goatty.dialog.c)
                .clickable(remember { MutableInteractionSource() }, null) { },
        ) { Found(all, hint, onClose, start, onPick, Modifier) }
    }
}

@Composable
private fun Found(all: List<Entry>, hint: String, onClose: () -> Unit, start: String, onPick: (Entry) -> Unit, modifier: Modifier) {
    var query by remember { mutableStateOf(start) }
    var chosen by remember { mutableIntStateOf(0) }
    val labels = remember(all) { all.map { e -> (listOf(e.name) + listOfNotNull(e.detail, e.kind.ifEmpty { null }) + e.words).filter { it.isNotBlank() }.joinToString("\n") } }
    val found = remember(query, labels) { search(query.trim(), labels).map { all[it.index.toInt()] to it.positions.map(UInt::toInt).toSet() } }
    val focus = remember { FocusRequester() }
    val list = rememberLazyListState()
    // The menu it was opened from may still have the keys.
    val front = LocalWindowInfo.current.isWindowFocused
    val keyboard = LocalSoftwareKeyboardController.current
    LaunchedEffect(front) {
        focus.requestFocus()
        if (front) keyboard?.show()
    }
    LaunchedEffect(query) {
        chosen = 0
        list.scrollToItem(0)
    }
    LaunchedEffect(chosen) { if (list.layoutInfo.visibleItemsInfo.none { it.index == chosen }) list.scrollToItem(chosen.coerceAtLeast(0)) }
    Column(
        modifier.fillMaxWidth().onPreviewKeyEvent {
            if (it.type != KeyEventType.KeyDown) return@onPreviewKeyEvent false
            when (it.key) {
                Key.DirectionDown -> chosen = (chosen + 1).coerceAtMost(found.lastIndex)
                Key.DirectionUp -> chosen = (chosen - 1).coerceAtLeast(0)
                Key.Escape -> onClose()
                else -> return@onPreviewKeyEvent false
            }
            true
        },
    ) {
        Row(Modifier.fillMaxWidth().heightIn(min = 60.dp).padding(horizontal = 6.dp), Arrangement.spacedBy(6.dp), Alignment.CenterVertically) {
            IconAction(R.drawable.ic_arrow_left, "Close", goatty.text.c, onClick = onClose)
            Box(Modifier.weight(1f), Alignment.CenterStart) {
                if (query.isEmpty()) Text(hint, color = goatty.faint.c, style = MaterialTheme.typography.bodyLarge)
                BasicTextField(
                    query, { query = it }, Modifier.fillMaxWidth().focusRequester(focus).semantics { contentDescription = hint },
                    textStyle = MaterialTheme.typography.bodyLarge.copy(color = goatty.text.c), singleLine = true, cursorBrush = SolidColor(goatty.accent.c),
                    keyboardOptions = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, imeAction = ImeAction.Go),
                    keyboardActions = KeyboardActions { found.getOrNull(chosen)?.let { onPick(it.first) } },
                )
            }
            if (query.isNotEmpty()) IconAction(R.drawable.ic_x, "Clear") { query = "" }
        }
        if (found.isEmpty()) {
            Text("Nothing found", Modifier.padding(24.dp), goatty.muted.c, style = MaterialTheme.typography.bodyLarge)
            return@Column
        }
        LazyColumn(Modifier.weight(1f, fill = false), list, contentPadding = PaddingValues(horizontal = 8.dp, vertical = 4.dp)) {
            itemsIndexed(found) { i, (e, marked) ->
                Row(
                    Modifier.fillMaxWidth().clip(MaterialTheme.shapes.medium).background(if (i == chosen) goatty.surfaceHover.c else goatty.surface.c.copy(alpha = 0f)).clickable { onPick(e) }
                        .heightIn(min = 52.dp).padding(horizontal = 12.dp, vertical = 8.dp),
                    Arrangement.spacedBy(14.dp), Alignment.CenterVertically,
                ) {
                    Box(Modifier.size(28.dp), Alignment.Center) {
                        if (e.workspace != null) Monogram(e.workspace, e.name, 28.dp) else if (e.program != null) ProgramMark(e.program, 20.dp) else Glyph(e.icon, tint = e.tint?.c ?: goatty.muted.c)
                    }
                    Column(Modifier.weight(1f)) {
                        Text(marked(e.name, marked), color = goatty.text.c, style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        if (!e.detail.isNullOrEmpty()) Text(e.detail, color = goatty.muted.c, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    if (e.kind.isNotEmpty()) Text(e.kind, color = goatty.faint.c, style = MaterialTheme.typography.labelMedium)
                }
            }
        }
    }
}

/** The characters that fit, in the accent's color. */
@Composable
private fun marked(name: String, at: Set<Int>): AnnotatedString {
    if (at.isEmpty()) return AnnotatedString(name)
    val style = SpanStyle(goatty.accentText.c, fontWeight = FontWeight.SemiBold)
    return buildAnnotatedString {
        // The core counts characters, not Java's halves of them.
        var n = 0
        var i = 0
        while (i < name.length) {
            val c = name.codePointAt(i)
            val end = i + Character.charCount(c)
            if (n in at) pushStyle(style)
            append(name.substring(i, end))
            if (n in at) pop()
            n++
            i = end
        }
    }
}
