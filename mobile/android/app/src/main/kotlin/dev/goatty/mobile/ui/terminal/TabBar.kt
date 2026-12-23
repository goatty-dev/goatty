package dev.goatty.mobile.ui.terminal

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.animateScrollBy
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.indication
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.ripple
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
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.addOutline
import androidx.compose.ui.graphics.drawOutline
import androidx.compose.ui.graphics.drawscope.clipPath
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.util.lerp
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
import dev.goatty.mobile.ui.Monogram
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

private fun keyOf(tab: ULong) = "tab $tab"

private val Piece.key: String get() = when (this) {
    is Piece.Sign -> "sign ${host}"
    is Piece.Of -> keyOf(tab.id)
    is Piece.Away -> "away ${where.label}"
}

/** The workspace's tabs, over the terminal. */
@Composable
fun TabBar(
    ws: WorkspaceView, active: ULong, hosts: List<HostView>, s: Settings, folded: List<String>, window: Window, splitMap: Boolean, act: BarActions = BarActions(), pager: Pager = remember { Pager() },
) {
    val slim = window.low || s.tabLook == TabLook.COMPACT
    val high = if (slim) 30.dp else 34.dp
    val all = pieces(ws, folded)
    val front = pager.front?.tab ?: active
    val list = rememberLazyListState()
    Follow(list, all, front)
    // Everything in this row is as high as a tab.
    Row(Modifier.fillMaxWidth().height(if (slim) 36.dp else 44.dp).padding(start = 8.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        Home(ws, act, high)
        LazyRow(
            Modifier.weight(1f).padding(horizontal = 6.dp).fades(list).glide(list, pager, active, ws.tabs, hosts, false), list, horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically,
        ) {
            items(all, key = { it.key }) { p ->
                val row = Modifier.height(high).widthIn(max = 200.dp)
                when (p) {
                    is Piece.Sign -> Sign(p, hosts, row, act)
                    is Piece.Away -> Away(p.where, hosts, row, act)
                    is Piece.Of -> Tab(p.tab, p.name, p.tab.id == front, hosts, s, act, row)
                }
            }
        }
        val several = ws.tabs.find { it.id == active }?.panes.orEmpty().size
        if (splitMap && several > 1) BarButton(R.drawable.ic_columns_2, "$several panes", high, goatty.accentText.c, act.panes)
        BarButton(R.drawable.ic_plus, "New tab", high, onClick = act.new)
        BarButton(R.drawable.ic_ellipsis, "Terminal menu", high, onClick = act.menu)
    }
}

/** Moves the list as little as it takes to see the tab in front. */
@Composable
private fun Follow(list: LazyListState, all: List<Piece>, front: ULong) = LaunchedEffect(front, all.size) {
    val at = all.indexOfFirst { it is Piece.Of && it.tab.id == front }
    if (at < 0) return@LaunchedEffect
    val seen = list.layoutInfo
    val item = seen.visibleItemsInfo.find { it.index == at } ?: return@LaunchedEffect list.animateScrollToItem(at)
    val over = item.offset + item.size - seen.viewportEndOffset
    if (item.offset < 0) list.animateScrollBy(item.offset.toFloat()) else if (over > 0) list.animateScrollBy(over.toFloat())
}

/** Where more tabs are, those at the edge fade instead of being cut. */
private fun Modifier.fades(list: LazyListState) = graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }.drawWithContent {
    drawContent()
    val part = (18.dp.toPx() / size.width).coerceAtMost(0.5f)
    val (gone, there) = Color.Transparent to Color.Black
    if (list.canScrollBackward) drawRect(Brush.horizontalGradient(0f to gone, part to there), blendMode = BlendMode.DstIn)
    if (list.canScrollForward) drawRect(Brush.horizontalGradient(1 - part to there, 1f to gone), blendMode = BlendMode.DstIn)
}

/**
 * What marks the tab in front, behind the tabs: it goes from one to the next
 * along with the pages under it.
 */
@Composable
private fun Modifier.glide(list: LazyListState, pager: Pager, active: ULong, tabs: List<TabView>, hosts: List<HostView>, upright: Boolean, wide: Dp? = null): Modifier {
    val back = goatty.control.c
    val shape = MaterialTheme.shapes.small
    val several = tabs.distinctBy { it.hostId }.size > 1
    fun line(tab: ULong) = if (several) tabs.find { it.id == tab }?.let { t -> hosts.find { it.host.id == t.hostId }?.color?.c } else null
    return drawBehind {
        val front = pager.front?.tab ?: active
        val beside = pager.beside?.tab ?: front
        val part = pager.part
        val seen = list.layoutInfo.visibleItemsInfo
        fun find(tab: ULong) = seen.find { it.key == keyOf(tab) }
        val long = if (upright) size.height else size.width
        // One that's scrolled away is somewhere past the end on its side.
        val a = find(front) ?: if (part == 0f) return@drawBehind else null
        val b = find(beside)
        val (from, to) = (a ?: b ?: return@drawBehind) to (b ?: a!!)
        val away = { other: Int -> if (tabs.indexOfFirst { it.id == front } < tabs.indexOfFirst { it.id == beside }) -other.toFloat() else long }
        val start = lerp(a?.offset?.toFloat() ?: away(from.size), b?.offset?.toFloat() ?: if (a == null) 0f else long - away(0), part)
        val length = lerp(from.size.toFloat(), to.size.toFloat(), part)
        val across = wide?.toPx() ?: if (upright) size.width else size.height
        val at = if (upright) Offset((size.width - across) / 2, start) else Offset(start, 0f)
        val room = if (upright) Size(across, length) else Size(length, across)
        clipRect {
            translate(at.x, at.y) {
                val outline = shape.createOutline(room, layoutDirection, this)
                drawOutline(outline, back)
                val color = line(front)?.let { f -> androidx.compose.ui.graphics.lerp(f, line(beside) ?: f, part) }
                if (color != null) clipPath(Path().apply { addOutline(outline) }) { drawRect(color, size = Size(room.width, 2.dp.toPx())) }
            }
        }
    }
}

/** The workspace: leads to the start screen; held, to another workspace. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun Home(ws: WorkspaceView, act: BarActions, high: Dp, named: Boolean = false, modifier: Modifier = Modifier) {
    val touch = remember { MutableInteractionSource() }
    // The whole height of the bar takes the finger, the tile shows it.
    Box(
        modifier.fillMaxHeight().combinedClickable(
            touch, null, onClickLabel = "Start screen", role = Role.Button, onLongClickLabel = "Switch workspace", onLongClick = act.switch, onClick = act.home,
        ).semantics(mergeDescendants = true) { contentDescription = "Workspace ${ws.name}" + if (ws.saved) "" else ", not saved on its host yet" },
        Alignment.CenterStart,
    ) {
        Row(
            Modifier.height(high).clip(MaterialTheme.shapes.small).indication(touch, ripple()).padding(end = if (named) 10.dp else 0.dp).clearAndSetSemantics {},
            Arrangement.spacedBy(10.dp), Alignment.CenterVertically,
        ) {
            Box {
                Monogram(ws.uid, ws.name, high, MaterialTheme.shapes.small)
                if (!ws.saved) Box(Modifier.align(Alignment.TopEnd).padding(3.dp)) { Dot(goatty.warning.c, 6.dp) }
            }
            if (named) Text(ws.name, Modifier.weight(1f, fill = false), goatty.text.c, style = MaterialTheme.typography.titleSmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

/** A button as high as the tabs next to it. */
@Composable
private fun BarButton(icon: Int, label: String, high: Dp, tint: Color = goatty.muted.c, onClick: () -> Unit) {
    val touch = remember { MutableInteractionSource() }
    Box(Modifier.width(high + 6.dp).fillMaxHeight().clickable(touch, null, role = Role.Button, onClick = onClick), Alignment.Center) {
        Box(Modifier.size(high).clip(MaterialTheme.shapes.small).indication(touch, ripple()), Alignment.Center) { Glyph(icon, label, 20.dp, tint) }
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
private fun Tab(tab: TabView, name: String, on: Boolean, hosts: List<HostView>, s: Settings, act: BarActions, modifier: Modifier, folder: Boolean = false) {
    val host = hosts.find { it.host.id == tab.hostId }
    val percent = tab.report?.takeIf { it.state == ProgramState.WORKING }?.percent
    val accent = goatty.accent.c
    val away = host != null && host.phase != Phase.Connected
    Row(
        modifier.clip(MaterialTheme.shapes.small)
            .combinedClickable(onLongClickLabel = "Tab options", onLongClick = { act.options(tab) }, onClick = { if (on) act.options(tab) else act.select(tab) })
            .drawBehind {
                val thick = 2.dp.toPx()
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
    ws: WorkspaceView, active: ULong, hosts: List<HostView>, s: Settings, folded: List<String>, act: BarActions = BarActions(), pager: Pager = remember { Pager() },
    /** Fixed by the window's fold; null: what the user dragged it to. */
    width: Dp? = null,
    collapsed: Boolean = false, onWidth: (Float) -> Unit = {}, onCollapse: () -> Unit = {},
) {
    val front = pager.front?.tab ?: active
    val list = rememberLazyListState()
    if (collapsed) {
        Column(Modifier.width(52.dp).fillMaxHeight(), horizontalAlignment = Alignment.CenterHorizontally) {
            Home(ws, act, 34.dp, modifier = Modifier.height(48.dp))
            IconAction(R.drawable.ic_panel_left_open, "Show the tabs", onClick = onCollapse)
            LazyColumn(Modifier.weight(1f).glide(list, pager, active, ws.tabs, emptyList(), true, 40.dp), list, horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(4.dp)) {
                items(ws.tabs, key = { keyOf(it.id) }) { t ->
                    Box(
                        Modifier.size(40.dp).clip(MaterialTheme.shapes.small).clickable { act.select(t) }
                            .semantics { contentDescription = tabNames(ws.tabs)[ws.tabs.indexOf(t)] },
                        Alignment.Center,
                    ) {
                        ProgramMark(t.front?.icon ?: ProgramIcon.Terminal, 20.dp)
                        Box(Modifier.align(Alignment.BottomEnd).padding(2.dp).background(goatty.sidebar.c, CircleShape)) { Mark(t, t.id == front) }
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
                Home(ws, act, 34.dp, named = true, Modifier.weight(1f))
                if (width == null) IconAction(R.drawable.ic_panel_left_close, "Hide the tabs", onClick = onCollapse)
            }
            LazyColumn(Modifier.weight(1f).glide(list, pager, active, ws.tabs, hosts, true), list, verticalArrangement = Arrangement.spacedBy(3.dp)) {
                items(pieces(ws, folded), key = { it.key }) { p ->
                    val row = Modifier.fillMaxWidth()
                    when (p) {
                        is Piece.Sign -> Sign(p, hosts, row.height(34.dp), act)
                        is Piece.Away -> Away(p.where, hosts, row.height(40.dp), act)
                        is Piece.Of -> Tab(p.tab, p.name, p.tab.id == front, hosts, s, act, row.heightIn(min = 46.dp), folder = true)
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
