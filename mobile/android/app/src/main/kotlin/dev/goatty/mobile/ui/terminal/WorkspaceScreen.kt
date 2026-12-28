package dev.goatty.mobile.ui.terminal

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.Elsewhere
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.Opening
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.ProgramIcon
import dev.goatty.mobile.core.RunningCard
import dev.goatty.mobile.core.TabView
import dev.goatty.mobile.core.Target
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.core.WorkspaceAction
import dev.goatty.mobile.core.WorkspaceView
import dev.goatty.mobile.core.search
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Asking
import dev.goatty.mobile.ui.Dot
import dev.goatty.mobile.ui.Fact
import dev.goatty.mobile.ui.Facts
import dev.goatty.mobile.ui.FilterField
import dev.goatty.mobile.ui.Finder
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Menu
import dev.goatty.mobile.ui.MenuItem
import dev.goatty.mobile.ui.Monogram
import dev.goatty.mobile.ui.Notice
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.ProgramTile
import dev.goatty.mobile.ui.ReportLine
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.color
import dev.goatty.mobile.ui.front
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.DEMO
import dev.goatty.mobile.ui.hosts.HostTile
import dev.goatty.mobile.ui.hosts.Place
import dev.goatty.mobile.ui.hosts.busy
import dev.goatty.mobile.ui.hosts.computers
import dev.goatty.mobile.ui.hosts.nameOf
import dev.goatty.mobile.ui.hosts.of
import dev.goatty.mobile.ui.hosts.shortPath
import dev.goatty.mobile.ui.hosts.ways
import dev.goatty.mobile.ui.hosts.words
import dev.goatty.mobile.ui.label
import dev.goatty.mobile.ui.words
import kotlinx.coroutines.delay

/** What the overview leads to; empty in pictures. */
class WorkspaceActions(
    val back: () -> Unit = {},
    val tab: (TabView) -> Unit = {},
    val options: (TabView) -> Unit = {},
    val new: (HostView) -> Unit = {},
    val reattach: (TabView) -> Unit = {},
    val end: (TabView) -> Unit = {},
    val session: (RunningCard) -> Unit = {},
    /** A first tab on a host the workspace isn't on yet. */
    val add: (HostView) -> Unit = {},
    val host: (HostView) -> Unit = {},
    /** A host the workspace has tabs on, elsewhere. */
    val connect: (Elsewhere) -> Unit = {},
    val switch: () -> Unit = {},
    val rename: () -> Unit = {},
    val pin: () -> Unit = {},
    val close: () -> Unit = {},
)

/** The open workspace with all its tabs, to see them all and to find one. */
@Composable
fun WorkspaceScreen(state: AppState) {
    val core = state.core
    val workspace by core.workspace.collectAsStateWithLifecycle()
    val hosts by core.hosts.collectAsStateWithLifecycle()
    val start by core.start.collectAsStateWithLifecycle()
    val opening by core.opening.collectAsStateWithLifecycle()
    val settings by core.settings.collectAsStateWithLifecycle()
    var sheet by remember { mutableStateOf<Sheet?>(null) }
    val ws = workspace
    LaunchedEffect(ws == null, opening == null) {
        // Closed, here or on another device. The next one may be on its way.
        delay(600)
        if (ws == null && opening == null && state.top == Screen.Workspace) state.back()
    }
    // What runs there without a tab shows up too.
    LaunchedEffect(ws?.uid) {
        ws?.hosts?.let { all -> state.run({ all.forEach { core.app.refresh(it.hostId) } }, failed = {}) }
        core.reread(Topic.WORKSPACES)
    }
    fun phase(host: String) = hosts.of(host)?.phase

    /** Change the workspace, and then see it in the terminal. */
    fun there(action: WorkspaceAction) = state.run({
        core.app.act(action)
        core.reread(Topic.WORKSPACES)
    }, done = { state.go(Screen.Terminal) })
    WorkspacePage(
        ws, hosts, start.running, opening, settings.pinned != null && settings.pinned == ws?.uid,
        WorkspaceActions(
            back = { state.back() },
            // Where nothing is connected, that's the first thing to do, and it may need the user.
            tab = { if (phase(it.hostId) == Phase.Connected) there(WorkspaceAction.SelectTab(it.id)) else state.open(Target.Session(it.hostId, it.focused)) },
            options = { sheet = Sheet.Tab(it.id) },
            new = { there(WorkspaceAction.NewTab(it.host.id)) },
            reattach = { there(WorkspaceAction.Reattach(it.id)) },
            end = { state.act(WorkspaceAction.EndDetached(it.id)) },
            session = { state.open(Target.Session(it.hostId, it.session)) },
            add = { state.open(Target.AddHost(it.host.id)) },
            host = { state.go(Screen.Host(it.host.id)) },
            connect = { e -> e.hostId?.let { id -> state.run({ core.app.connect(id) }) } ?: state.go(Screen.AddHost) },
            switch = { state.finder = Finder.WORKSPACES },
            rename = { ws?.let { state.asking = Asking.Rename(it.uid, it.name) } },
            pin = { ws?.let { w -> state.run({ core.change { it.copy(pinned = if (it.pinned == w.uid) null else w.uid) } }) } },
            close = { ws?.let { state.asking = Asking.Close(it.uid, it.name) } },
        ),
    )
    if (ws != null) TabSheets(state, sheet, ws, hosts, null) { sheet = it }
}

/** From this many on, looking for one takes longer than typing a part of its name. */
private const val MANY = 7

@Composable
fun WorkspacePage(
    ws: WorkspaceView?, hosts: List<HostView>,
    /** What runs without being in a tab. */
    running: List<RunningCard>,
    way: Opening? = null, pinned: Boolean = false, act: WorkspaceActions = WorkspaceActions(), look: String = "",
) {
    var query by rememberSaveable { mutableStateOf(look) }
    val names = remember(ws?.tabs) { tabNames(ws?.tabs.orEmpty()) }
    val inside = ws?.hosts.orEmpty().map { it.hostId }
    val loose = running.filter { it.workspace == null && it.hostId in inside }
    val many = ws != null && ws.tabs.size + ws.detached.size + loose.size >= MANY

    /** Found: next time it's another one. */
    fun found(go: () -> Unit) = {
        query = ""
        go()
    }
    fun host(id: String) = hosts.of(id)
    fun words(t: TabView) = t.panes.flatMap { listOfNotNull(it.title, it.process, it.cwd, it.report?.app) } + listOfNotNull(host(t.hostId)?.let { hosts.nameOf(it.host) }, t.report?.words())
    Page(
        ws?.name.orEmpty(), act.back, sign = { if (ws != null) Monogram(ws.uid, ws.name, 32.dp) },
        actions = { if (ws != null) More(pinned, act) },
        top = if (many) ({ FilterField(query, { query = it }, "Find a tab") }) else null,
    ) {
        way?.error?.let { Notice(goatty.dangerTone, "That didn't work", it, R.drawable.ic_circle_x) }
        if (ws == null) {
            if (way?.error == null) Box(Modifier.fillMaxWidth().padding(48.dp), Alignment.Center) { Spinner() }
            return@Page
        }
        val wanted = query.trim().takeIf { many }.orEmpty()
        fun <T> List<T>.fitting(labels: (T) -> List<String?>): List<T> {
            if (wanted.isEmpty()) return this
            val hits = search(wanted, map { labels(it).filterNot(String?::isNullOrBlank).joinToString("\n") }).map { it.index.toInt() }.toSet()
            return filterIndexed { i, _ -> i in hits }
        }
        val tabs = ws.tabs.fitting { listOf(names[ws.tabs.indexOf(it)]) + words(it) }
        for (part in ws.hosts) {
            val on = tabs.filter { it.hostId == part.hostId }
            if (on.isEmpty() && wanted.isNotEmpty()) continue
            val h = host(part.hostId)
            if (h != null) HostTitle(h, hosts, act)
            Group {
                for (t in on) TabItem(t, names[ws.tabs.indexOf(t)], t.id == ws.active, found { act.tab(t) }, { act.options(t) }) {
                    if (t.report == null) t.mark?.let { Dot(it.color(), 8.dp) }
                    IconAction(R.drawable.ic_ellipsis, "Options for ${names[ws.tabs.indexOf(t)]}") { act.options(t) }
                }
            }
        }
        if (wanted.isEmpty()) for (e in ws.elsewhere) Group {
            val h = e.hostId?.let(::host)
            val sign: @Composable () -> Unit = { if (h != null) HostTile(h) else Glyph(R.drawable.ic_server) }
            Item(h?.let { hosts.nameOf(it.host) } ?: e.label, if (h == null) "Has tabs too, but isn't among your hosts" else "Has tabs too", leading = sign, onClick = { act.connect(e) }) {
                if (h?.busy == true) Spinner() else Glyph(if (h == null) R.drawable.ic_plus else R.drawable.ic_plug, null, 20.dp)
            }
        }
        val detached = ws.detached.fitting { listOf(it.label) + words(it) }
        if (detached.isNotEmpty()) {
            SectionTitle("Detached")
            Group {
                for (t in detached) TabItem(t, t.label, false, found { act.reattach(t) }, null, host(t.hostId).takeIf { ws.hosts.size > 1 }, hosts) { IconAction(R.drawable.ic_x, "End ${t.label}") { act.end(t) } }
            }
        }
        val others = loose.fitting { listOf(it.label(), it.process, it.cwd) }
        if (others.isNotEmpty()) {
            SectionTitle("In no tab")
            Group { for (r in others) Item(r.label(), leading = { ProgramTile(r.icon) }, below = { Place(host(r.hostId).takeIf { ws.hosts.size > 1 }, hosts, r.cwd, r.created) }, onClick = found { act.session(r) }) }
        }
        if (wanted.isNotEmpty()) {
            if (tabs.isEmpty() && detached.isEmpty() && others.isEmpty()) Text("Nothing found", Modifier.padding(8.dp), goatty.muted.c, style = MaterialTheme.typography.bodyLarge)
            return@Page
        }
        val free = hosts.computers().filter { h -> h.host.id != DEMO && hosts.ways(h.host.id).none { w -> w.host.id in inside || ws.elsewhere.any { it.hostId == w.host.id } } }
        if (free.isNotEmpty()) {
            SectionTitle("New tab on another host")
            Group {
                for (h in free) Item(hosts.nameOf(h.host), leading = { HostTile(h) }, onClick = { act.add(h) }) {
                    if (h.busy) Spinner() else Glyph(if (h.phase == Phase.Connected) R.drawable.ic_plus else R.drawable.ic_plug, null, 20.dp)
                }
            }
        }
    }
}

/** What can be done with the workspace as a whole. */
@Composable
private fun More(pinned: Boolean, act: WorkspaceActions) {
    var open by remember { mutableStateOf(false) }
    Box {
        IconAction(R.drawable.ic_ellipsis, "Workspace options") { open = true }
        Menu(open, { open = false }) {
            fun then(does: () -> Unit) = {
                open = false
                does()
            }
            MenuItem("Switch workspace", R.drawable.ic_arrow_left_right, onClick = then(act.switch))
            MenuItem(if (pinned) "Don't open at the start" else "Open at the start", R.drawable.ic_bookmark, onClick = then(act.pin))
            MenuItem("Rename", R.drawable.ic_tag, onClick = then(act.rename))
            MenuItem("Close", R.drawable.ic_x, danger = true, onClick = then(act.close))
        }
    }
}

/** The host the tabs below it are on, and what it needs. */
@Composable
private fun HostTitle(h: HostView, hosts: List<HostView>, act: WorkspaceActions) {
    Row(Modifier.fillMaxWidth().padding(start = 4.dp, top = 4.dp).heightIn(min = 40.dp), Arrangement.spacedBy(10.dp), Alignment.CenterVertically) {
        HostTile(h, 26.dp, state = false)
        Text(
            hosts.nameOf(h.host), Modifier.weight(1f).semantics { heading() }, goatty.text.c,
            style = MaterialTheme.typography.titleSmall, maxLines = 1, overflow = TextOverflow.Ellipsis,
        )
        when {
            h.phase == Phase.Connected -> IconAction(R.drawable.ic_plus, "New tab on ${hosts.nameOf(h.host)}", goatty.accentText.c) { act.new(h) }
            else -> {
                Text(h.words(), color = goatty.muted.c, style = MaterialTheme.typography.bodyMedium, maxLines = 1)
                if (h.busy) Box(Modifier.padding(end = 12.dp)) { Spinner(16.dp) } else IconAction(R.drawable.ic_plug, "Show ${hosts.nameOf(h.host)}") { act.host(h) }
            }
        }
    }
}

@Composable
private fun TabItem(
    t: TabView, name: String, on: Boolean, onClick: () -> Unit, onOptions: (() -> Unit)?, host: HostView? = null, hosts: List<HostView> = emptyList(), trailing: @Composable RowScope.() -> Unit,
) = Item(
    name, leading = { ProgramTile(t.front?.icon ?: ProgramIcon.Terminal) }, on = on, onClick = onClick, onLongClick = onOptions, trailing = trailing,
    below = {
        Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
            ReportLine(t.report)
            val cwd = t.front?.cwd
            if (host != null) Place(host, hosts, cwd)
            else if (cwd != null || t.panes.size > 1) Facts {
                if (cwd != null) Fact(R.drawable.ic_folder_open, shortPath(cwd), path = true)
                if (t.panes.size > 1) Fact(R.drawable.ic_columns_2, "${t.panes.size} panes", whole = true)
            }
        }
    },
)
