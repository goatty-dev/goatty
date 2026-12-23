package dev.goatty.mobile.ui.terminal

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.goatty.mobile.R
import dev.goatty.mobile.core.Elsewhere
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.ProgramIcon
import dev.goatty.mobile.core.ProgramState
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.core.TabLook
import dev.goatty.mobile.core.TabView
import dev.goatty.mobile.core.WorkspaceAction
import dev.goatty.mobile.core.WorkspaceView
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Dot
import dev.goatty.mobile.ui.Finder
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.ProgramMark
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.Window
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.color
import dev.goatty.mobile.ui.front
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.busy
import dev.goatty.mobile.ui.hosts.nameOf
import dev.goatty.mobile.ui.hosts.shortPath
import dev.goatty.mobile.ui.words

/** What the tabs lead to; empty in pictures. */
class BarActions(
    val home: () -> Unit = {},
    val switch: () -> Unit = {},
    val select: (TabView) -> Unit = {},
    val options: (TabView) -> Unit = {},
    val new: () -> Unit = {},
    val panes: () -> Unit = {},
    val menu: () -> Unit = {},
    val connect: (Elsewhere) -> Unit = {},
    val fold: (String) -> Unit = {},
)

fun barActions(state: AppState, term: TerminalState) = BarActions(
    home = { state.back() },
    switch = { state.finder = Finder.WORKSPACES },
    select = { state.act(WorkspaceAction.SelectTab(it.id)) },
    options = { term.sheet = Sheet.Tab(it.id) },
    new = { state.act(WorkspaceAction.NewTab(null)) },
    panes = { term.sheet = Sheet.Panes },
    menu = { term.sheet = Sheet.Menu },
    connect = { e -> e.hostId?.let { state.core.app.connect(it) } ?: state.go(Screen.EditHost(null)) },
    fold = { if (it in term.folded) term.folded -= it else term.folded += it },
)

/** A row of the bar: a host's sign, one of its tabs, or a host that isn't connected. */
private sealed interface Piece {
    data class Sign(val host: String, val tabs: Int, val folded: Boolean) : Piece
    data class Of(val tab: TabView, val name: String) : Piece
    data class Away(val where: Elsewhere) : Piece
}

private fun pieces(ws: WorkspaceView, folded: List<String>): List<Piece> = buildList {
    val names = tabNames(ws.tabs).zip(ws.tabs).associate { (name, tab) -> tab.id to name }
    val byHost = ws.tabs.groupBy { it.hostId }
    // One host needs no sign.
    val signs = byHost.size > 1
    for ((host, tabs) in byHost) {
        val away = signs && host in folded
        if (signs) add(Piece.Sign(host, tabs.size, away))
        // The one in front stays, or nobody knows where they are.
        for (t in tabs) if (!away || t.id == ws.active) add(Piece.Of(t, names.getValue(t.id)))
    }
    ws.elsewhere.forEach { add(Piece.Away(it)) }
}

private val Piece.key: String get() = when (this) {
    is Piece.Sign -> "sign ${host}"
    is Piece.Of -> "tab ${tab.id}"
    is Piece.Away -> "away ${where.label}"
}

/** The workspace's tabs, over the terminal. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun TabBar(ws: WorkspaceView, active: ULong, hosts: List<HostView>, s: Settings, folded: List<String>, window: Window, splitMap: Boolean, act: BarActions = BarActions()) {
    val slim = window.low || s.tabLook == TabLook.COMPACT
    val all = pieces(ws, folded)
    val list = rememberLazyListState()
    LaunchedEffect(active, all.size) {
        val at = all.indexOfFirst { it is Piece.Of && it.tab.id == active }
        if (at >= 0 && list.layoutInfo.visibleItemsInfo.none { it.index == at && it.offset >= 0 && it.offset + it.size <= list.layoutInfo.viewportEndOffset }) list.animateScrollToItem(at)
    }
    Row(Modifier.fillMaxWidth().height(if (slim) 36.dp else 44.dp), verticalAlignment = Alignment.CenterVertically) {
        WorkspaceName(ws, act, Modifier.fillMaxHeight(), if (window.wide || window.low) 180.dp else 84.dp)
        LazyRow(Modifier.weight(1f), list, horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
            items(all, key = { it.key }) { p ->
                val row = Modifier.height(if (slim) 30.dp else 34.dp).widthIn(max = 200.dp)
                when (p) {
                    is Piece.Sign -> Sign(p, hosts, row, act)
                    is Piece.Away -> Away(p.where, hosts, row, act)
                    is Piece.Of -> Tab(p.tab, p.name, p.tab.id == active, hosts, s, act, row, ws.tabs.any { it.hostId != p.tab.hostId })
                }
            }
        }
        val several = ws.tabs.find { it.id == active }?.panes.orEmpty().size
        if (splitMap && several > 1) {
            IconAction(R.drawable.ic_columns_2, "$several panes", goatty.accentText.c, onClick = act.panes)
        }
        IconAction(R.drawable.ic_plus, "New tab", onClick = act.new)
        IconAction(R.drawable.ic_ellipsis, "Terminal menu", onClick = act.menu)
    }
}

/** Leads to the start screen; held, to another workspace. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun WorkspaceName(ws: WorkspaceView, act: BarActions, modifier: Modifier, room: Dp) {
    Row(
        modifier.clip(MaterialTheme.shapes.small).combinedClickable(onClickLabel = "Start screen", role = Role.Button, onLongClickLabel = "Switch workspace", onLongClick = act.switch, onClick = act.home)
            .padding(start = 12.dp, end = 10.dp).semantics(mergeDescendants = true) { contentDescription = "Back" },
        Arrangement.spacedBy(8.dp), Alignment.CenterVertically,
    ) {
        Glyph(R.drawable.ic_arrow_left, null, 20.dp)
        Text(ws.name, Modifier.widthIn(max = room), goatty.text.c, style = MaterialTheme.typography.labelLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (!ws.saved) Dot(goatty.warning.c, 6.dp)
    }
}

@Composable
private fun Sign(p: Piece.Sign, hosts: List<HostView>, modifier: Modifier, act: BarActions) {
    val host = hosts.find { it.host.id == p.host }
    val name = host?.let { hosts.nameOf(it.host) } ?: "Unknown host"
    Row(
        modifier.clip(MaterialTheme.shapes.small).clickable(onClickLabel = if (p.folded) "Show its tabs" else "Fold its tabs") { act.fold(p.host) }.padding(horizontal = 8.dp),
        Arrangement.spacedBy(6.dp), Alignment.CenterVertically,
    ) {
        Dot(host?.color?.c ?: goatty.faint.c, 8.dp)
        Text(name, Modifier.weight(1f, fill = false), goatty.muted.c, style = MaterialTheme.typography.labelMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (p.folded) Text("${p.tabs}", color = goatty.faint.c, style = MaterialTheme.typography.labelMedium)
        if (host?.busy == true) Spinner(10.dp)
    }
}

/** A host the workspace also has tabs on. */
@Composable
private fun Away(e: Elsewhere, hosts: List<HostView>, modifier: Modifier, act: BarActions) {
    val host = hosts.find { it.host.id == e.hostId }
    val name = host?.let { hosts.nameOf(it.host) } ?: e.label
    Row(
        modifier.clip(MaterialTheme.shapes.small).background(goatty.control.c.copy(alpha = 0.5f)).clickable(onClickLabel = if (e.hostId == null) "Add this host" else "Connect") { act.connect(e) }.padding(horizontal = 10.dp),
        Arrangement.spacedBy(7.dp), Alignment.CenterVertically,
    ) {
        if (host?.busy == true) Spinner(13.dp) else Glyph(if (e.hostId == null) R.drawable.ic_plus else R.drawable.ic_plug, null, 14.dp)
        Text(name, color = goatty.muted.c, style = MaterialTheme.typography.labelLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

/** What's going on in a tab, for whoever can't see it. */
private fun TabView.state(): String? = report?.words() ?: mark?.words()

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun Tab(tab: TabView, name: String, on: Boolean, hosts: List<HostView>, s: Settings, act: BarActions, modifier: Modifier, colored: Boolean, folder: Boolean = false) {
    val host = hosts.find { it.host.id == tab.hostId }
    val line = if (colored) host?.color?.c else null
    val percent = tab.report?.takeIf { it.state == ProgramState.WORKING }?.percent
    val accent = goatty.accent.c
    val away = host != null && host.phase != Phase.Connected
    Row(
        modifier.clip(MaterialTheme.shapes.small).background(if (on) goatty.control.c else Color.Transparent)
            .combinedClickable(onLongClickLabel = "Tab options", onLongClick = { act.options(tab) }, onClick = { if (on) act.options(tab) else act.select(tab) })
            .drawBehind {
                val thick = 2.dp.toPx()
                if (line != null && on) drawRect(line, Offset(0f, 0f), Size(size.width, thick))
                if (percent != null) drawRect(accent, Offset(0f, size.height - thick), Size(size.width * percent.toInt() / 100f, thick))
            }
            .semantics {
                role = Role.Tab
                selected = on
                tab.state()?.let { stateDescription = it }
            }
            .padding(horizontal = 10.dp),
        Arrangement.spacedBy(8.dp), Alignment.CenterVertically,
    ) {
        if (s.tabIcons) ProgramMark(tab.front?.icon ?: ProgramIcon.Terminal, 16.dp, if (on) goatty.text.c else goatty.muted.c)
        Column(Modifier.weight(1f, fill = false)) {
            Text(
                name, color = if (away) goatty.faint.c else if (on) goatty.text.c else goatty.muted.c, maxLines = 1,
                overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.labelLarge,
            )
            val cwd = tab.front?.cwd
            if (folder && cwd != null) Text(shortPath(cwd), color = goatty.faint.c, maxLines = 1, overflow = TextOverflow.StartEllipsis, style = MaterialTheme.typography.labelSmall)
        }
        Mark(tab, on)
    }
}

/** One sign at most: what an agent does comes before what happened. */
@Composable
private fun Mark(tab: TabView, on: Boolean) {
    val report = tab.report
    val mark = tab.mark
    when {
        report?.state == ProgramState.WORKING -> CircularProgressIndicator(Modifier.size(11.dp), goatty.accent.c, 1.5.dp)
        report?.state == ProgramState.BLOCKED -> Glyph(R.drawable.ic_hand, null, 14.dp, goatty.warning.c)
        report?.state == ProgramState.ERROR -> Glyph(R.drawable.ic_circle_x, null, 14.dp, goatty.danger.c)
        report?.state == ProgramState.DONE && !on -> Glyph(R.drawable.ic_circle_check, null, 14.dp, goatty.success.c)
        mark == dev.goatty.mobile.core.Activity.BELL && !on -> Glyph(R.drawable.ic_bell, null, 13.dp, goatty.warning.c)
        mark != null && !on -> Dot(mark.color(), 7.dp)
    }
}

/** The tabs next to the terminal, where there's room for them. */
@Composable
fun SideTabs(
    ws: WorkspaceView, active: ULong, hosts: List<HostView>, s: Settings, folded: List<String>, act: BarActions = BarActions(),
    /** Fixed by the window's fold; null: what the user dragged it to. */
    width: Dp? = null,
    collapsed: Boolean = false, onWidth: (Float) -> Unit = {}, onCollapse: () -> Unit = {},
) {
    if (collapsed) {
        Column(Modifier.width(52.dp).fillMaxHeight(), horizontalAlignment = Alignment.CenterHorizontally) {
            IconAction(R.drawable.ic_arrow_left, "Back", onClick = act.home)
            IconAction(R.drawable.ic_panel_left_open, "Show the tabs", onClick = onCollapse)
            LazyColumn(Modifier.weight(1f), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(4.dp)) {
                items(ws.tabs, key = { it.id.toLong() }) { t ->
                    Box(
                        Modifier.size(40.dp).clip(MaterialTheme.shapes.small).background(if (t.id == active) goatty.control.c else Color.Transparent).clickable { act.select(t) }
                            .semantics { contentDescription = tabNames(ws.tabs)[ws.tabs.indexOf(t)] },
                        Alignment.Center,
                    ) {
                        ProgramMark(t.front?.icon ?: ProgramIcon.Terminal, 20.dp)
                        Box(Modifier.align(Alignment.BottomEnd).padding(2.dp).background(goatty.sidebar.c, CircleShape)) { Mark(t, t.id == active) }
                    }
                }
            }
            IconAction(R.drawable.ic_plus, "New tab", onClick = act.new)
            IconAction(R.drawable.ic_ellipsis, "Terminal menu", onClick = act.menu)
        }
        return
    }
    var own by remember(s.sidebarWidth) { mutableFloatStateOf(s.sidebarWidth) }
    Row(Modifier.width(width ?: own.dp).fillMaxHeight()) {
        Column(Modifier.weight(1f).padding(horizontal = 6.dp)) {
            Row(Modifier.fillMaxWidth().height(44.dp), verticalAlignment = Alignment.CenterVertically) {
                WorkspaceName(ws, act, Modifier.fillMaxHeight(), (own - 96).coerceAtLeast(40f).dp)
                Spacer(Modifier.weight(1f))
                if (width == null) IconAction(R.drawable.ic_panel_left_close, "Hide the tabs", onClick = onCollapse)
            }
            LazyColumn(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                items(pieces(ws, folded), key = { it.key }) { p ->
                    val row = Modifier.fillMaxWidth()
                    when (p) {
                        is Piece.Sign -> Sign(p, hosts, row.height(34.dp), act)
                        is Piece.Away -> Away(p.where, hosts, row.height(40.dp), act)
                        is Piece.Of -> Tab(p.tab, p.name, p.tab.id == active, hosts, s, act, row.heightIn(min = 46.dp), ws.tabs.any { it.hostId != p.tab.hostId }, folder = true)
                    }
                }
            }
            Row(Modifier.fillMaxWidth(), Arrangement.SpaceBetween) {
                IconAction(R.drawable.ic_plus, "New tab", onClick = act.new)
                if (ws.tabs.find { it.id == active }?.panes.orEmpty().size > 1) IconAction(R.drawable.ic_columns_2, "Panes", onClick = act.panes)
                IconAction(R.drawable.ic_ellipsis, "Terminal menu", onClick = act.menu)
            }
        }
        if (width == null) {
            Box(
                Modifier.width(10.dp).fillMaxHeight().semantics { contentDescription = "Change the width" }.pointerInput(Unit) {
                    detectHorizontalDragGestures(onDragEnd = { onWidth(own) }) { change, by ->
                        change.consume()
                        own = (own + by.toDp().value).coerceIn(140f, 480f)
                    }
                },
            )
        }
    }
}
