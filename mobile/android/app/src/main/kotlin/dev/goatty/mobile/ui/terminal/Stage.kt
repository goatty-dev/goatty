package dev.goatty.mobile.ui.terminal

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntRect
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.Area
import dev.goatty.mobile.core.Core
import dev.goatty.mobile.core.DividerView
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.PaneLink
import dev.goatty.mobile.core.PaneSpot
import dev.goatty.mobile.core.PaneView
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.ProgramState
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.core.Shown
import dev.goatty.mobile.core.TabView
import dev.goatty.mobile.core.WorkspaceAction
import dev.goatty.mobile.terminal.FontSet
import dev.goatty.mobile.terminal.PaneSource
import dev.goatty.mobile.terminal.TerminalOptions
import dev.goatty.mobile.terminal.TerminalView
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.LocalWindow
import dev.goatty.mobile.ui.Pill
import dev.goatty.mobile.ui.ProgramMark
import dev.goatty.mobile.ui.ProgramTile
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.front
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.label
import dev.goatty.mobile.ui.hosts.of
import dev.goatty.mobile.ui.hosts.words
import dev.goatty.mobile.ui.label
import dev.goatty.mobile.ui.words
import kotlin.math.roundToInt
import kotlinx.coroutines.delay

/** A pane and where it is, in the stage's pixels. */
private class Place(val spot: PaneSpot, val at: IntRect, val window: Boolean = false)

/** What the panes on screen have in common. */
class StageLook(val settings: Settings, val options: TerminalOptions, val fonts: FontSet)

/**
 * The tab in front, and while one follows another both of them. [splits]:
 * there's room for a tab's panes next to each other.
 */
@Composable
fun Stage(state: AppState, term: TerminalState, tab: TabView, tabs: List<TabView>, hosts: List<HostView>, panes: List<PaneView>, look: StageLook, splits: Boolean, modifier: Modifier = Modifier) {
    var origin by remember { mutableStateOf(IntOffset.Zero) }
    val pager = term.pager
    pager.scope = rememberCoroutineScope()
    term.splits = splits
    BoxWithConstraints(
        modifier.fillMaxSize().clipToBounds().background(goatty.sidebar.c).onGloballyPositioned { origin = it.positionInWindow().let { p -> IntOffset(p.x.roundToInt(), p.y.roundToInt()) } },
    ) {
        val density = LocalDensity.current
        with(density) {
            pager.span = constraints.maxWidth + 14.dp.toPx()
            pager.give = 72.dp.toPx()
            pager.fast = 420.dp.toPx()
        }
        val size = IntSize(constraints.maxWidth, constraints.maxHeight)
        val page = term.page(tab)
        // Before anything is drawn, or the new tab is there for a moment and then comes in. Does nothing for the page it knows.
        Snapshot.withoutReadObservation { pager.show(page, term::order) }
        for (other in pager.still) key(other) {
            val its = tabs.find { it.id == other.tab }
            if (its != null) {
                val shown = if (other.pane == null) its else its.copy(focused = other.pane)
                Box(Modifier.graphicsLayer { translationX = pager.offsetOf(other).roundToInt().toFloat() }.clearAndSetSemantics {}) {
                    Panes(state, term, shown, hosts, panes, look, splits, size, origin, live = false)
                }
            }
        }
        Box(Modifier.graphicsLayer { translationX = pager.offsetOf(page).roundToInt().toFloat() }) {
            Panes(state, term, tab, hosts, panes, look, splits, size, origin, live = true)
        }
    }
    // The pane in use has the keyboard, whichever view it's in now.
    val front = tab.front
    val free = term.sheet == null && state.finder == null
    LaunchedEffect(tab.id, front?.hostId, front?.session, front?.pane, free) {
        if (front == null) return@LaunchedEffect
        term.changed(front.hostId, front.session)
        if (free) term.focus(front.hostId, front.session)
    }
}

/**
 * A tab's panes: all of them next to each other where there's room
 * ([splits]), else the one in use, and a floating one over it. Not [live]:
 * how they look right now, for the way in or out.
 */
@Composable
private fun Panes(
    state: AppState, term: TerminalState, tab: TabView, hosts: List<HostView>, panes: List<PaneView>, look: StageLook, splits: Boolean, size: IntSize, origin: IntOffset, live: Boolean,
) {
    val front = tab.front
    Box(Modifier.fillMaxSize()) {
        val (w, h) = size.width to size.height
        val density = LocalDensity.current
        val gap = with(density) { 1.dp.roundToPx() }
        val whole = IntRect(0, 0, w, h)
        val base = tab.panes.filter { !it.floating }
        val side = splits && !tab.zoomed
        val fold = LocalWindow.current.hinge?.takeIf { it.upright }?.bounds?.let { it.left - origin.x to it.right - origin.x }?.takeIf { it.first > 0 && it.second < w }
        val middle = tab.dividers.find { it.path.isEmpty() && it.upright }?.at
        // The divider sits in the fold, and what's beside it takes the rest.
        fun across(x: Float): Int = if (fold == null || middle == null || !side) {
            (x * w).roundToInt()
        } else if (x <= middle) {
            (x / middle * (fold.first + fold.second) / 2).roundToInt()
        } else {
            ((fold.first + fold.second) / 2 + (x - middle) / (1 - middle) * (w - (fold.first + fold.second) / 2)).roundToInt()
        }
        fun place(a: Area) = IntRect(
            across(a.x) + if (a.x > 0.001f) gap / 2 else 0, (a.y * h).roundToInt() + if (a.y > 0.001f) gap / 2 else 0,
            across(a.x + a.width) - if (a.x + a.width < 0.999f) gap - gap / 2 else 0, (a.y * h + a.height * h).roundToInt() - if (a.y + a.height < 0.999f) gap - gap / 2 else 0,
        )
        val places = if (side) {
            base.map { Place(it, place(it.area)) } + tab.panes.filter { it.floating && !it.hidden }.sortedBy { it.session == tab.focused }.map {
                val (x, y) = (it.area.x * w).roundToInt() to (it.area.y * h).roundToInt()
                Place(it, IntRect(x, y, x + (it.area.width * w).roundToInt(), y + (it.area.height * h).roundToInt()), true)
            }
        } else {
            val behind = if (front?.floating == true) term.under(tab)?.takeIf { it != front } else null
            when {
                front == null -> emptyList()
                behind == null -> listOf(Place(front, whole))
                else -> listOf(Place(behind, whole), Place(front, IntRect(0, h / 8, w, h), true))
            }
        }

        val shown = places.map { Shown(it.spot.hostId, it.spot.session) }
        if (live) LaunchedEffect(shown) { state.run({ state.core.app.setVisible(shown) }) }

        Box(Modifier.fillMaxSize().background(goatty.divider.c))
        places.forEachIndexed { i, p ->
            key(i) {
                val inUse = p.spot.session == front?.session && p.spot.hostId == front.hostId
                val box = Modifier.offset { IntOffset(p.at.left, p.at.top) }.size(with(density) { p.at.width.toDp() }, with(density) { p.at.height.coerceAtLeast(0).toDp() })
                if (p.window && !side) {
                    // Over the others like a sheet: a touch beside it goes back to them.
                    Box(Modifier.fillMaxSize().background(goatty.scrim.c).clickable(remember { MutableInteractionSource() }, null, onClickLabel = "Back to the tab") {
                        places.firstOrNull { !it.window }?.let { state.act(WorkspaceAction.FocusPane(tab.id, it.spot.session)) }
                    })
                }
                Column(
                    if (!p.window) box else box.shadow(8.dp, MaterialTheme.shapes.medium).clip(MaterialTheme.shapes.medium).background(goatty.sidebar.c)
                        .border(1.dp, if (inUse) goatty.accent.c else goatty.border.c, MaterialTheme.shapes.medium).padding(1.dp),
                ) {
                    if (p.window) WindowBar(state, term, tab, p.spot, whole, if (side) p.at else null)
                    Slot(state, term, i, tab, p.spot, hosts.of(p.spot.hostId), panes.find { it.id == p.spot.pane }, look, inUse, side && places.size > 1, live, Modifier.weight(1f))
                }
                if (p.window && side) Corner(state, tab, p.spot, p.at, whole)
            }
        }
        if (side) {
            for (d in tab.dividers) key(d.path, d.index) { Handle(state, tab, d, w, h, ::across) }
        }
    }
}

/** Without a network, and not only on the way from one to the next. */
@Composable
private fun offline(core: Core): Boolean {
    val network by core.network.collectAsStateWithLifecycle()
    val away = network?.online == false
    val sure by produceState(false, away) {
        value = false
        if (away) {
            delay(1_500)
            value = true
        }
    }
    return away && sure
}

/** One pane: its terminal, and what there is to know about it. */
@Composable
private fun Slot(
    state: AppState, term: TerminalState, slot: Int, tab: TabView, spot: PaneSpot, host: HostView?, pane: PaneView?, look: StageLook, inUse: Boolean, among: Boolean, live: Boolean, modifier: Modifier,
) {
    val core = state.core
    val source = remember(spot.pane) { spot.pane?.let { core.app.pane(it) }?.let(::PaneSource) }
    val surface = if (live) term.surface(slot) else null
    surface?.show(source, spot.pane ?: 0uL, spot, tab.id)
    val gone = pane?.link is PaneLink.Exited || pane?.link is PaneLink.Lost
    Column(modifier.fillMaxWidth()) {
        // Next to others, the one in use speaks for all of them.
        if (pane != null && (inUse || gone)) {
            LinkBar(
                pane, host,
                onSignIn = { core.app.connect(pane.hostId) },
                onClose = { state.actAll(listOf(WorkspaceAction.FocusPane(tab.id, spot.session), WorkspaceAction.ClosePane)) },
                onNew = { state.act(WorkspaceAction.NewTab(spot.hostId)) },
                onClaim = {
                    source?.claimSize()
                    surface?.view?.wrote()
                },
                offline = offline(core),
            )
        }
        Box(Modifier.weight(1f).fillMaxWidth()) {
            if (surface == null) Still(source, look) else Live(state, surface, source, spot, look)
            if (source == null || pane == null) {
                Waiting(spot, host, onConnect = { core.app.connect(spot.hostId) }, onHost = { state.go(Screen.Host(spot.hostId)) })
            } else {
                surface?.status?.let { Scrolling(it, surface, term) }
            }
            if (term.sizing > 0f && inUse) SizeSign(term.sizing, surface?.status, Modifier.align(Alignment.Center))
            if (among && !inUse && look.settings.dimInactive > 0u) Box(Modifier.fillMaxSize().background(goatty.bg.c.copy(alpha = look.settings.dimInactive.toInt() / 100f)))
            val waits = spot.report?.takeIf { among && it.state == ProgramState.BLOCKED }
            if (waits != null) {
                Box(Modifier.fillMaxSize().border(2.dp, goatty.warning.c))
                Box(Modifier.align(Alignment.TopEnd).padding(10.dp)) { Pill(waits.words().orEmpty(), goatty.warningTone, R.drawable.ic_hand) }
            }
        }
    }
}

@Composable
private fun Live(state: AppState, surface: TermSlot, source: PaneSource?, spot: PaneSpot, look: StageLook) {
    // Under the search nothing gives it the focus back, or what's typed there runs here.
    val covered = state.finder != null
    AndroidView(
        { TerminalView(it) },
        Modifier.fillMaxSize(),
        update = { view ->
            view.isFocusable = !covered
            view.isFocusableInTouchMode = !covered
            surface.view = view
            view.host = surface
            view.keepScreenOn = look.settings.keepScreenOn
            view.apply(look.options, look.fonts)
            view.show(source)
        },
        onRelease = {
            it.show(null)
            it.host = null
            surface.view = null
        },
    )
    if (source != null) DisposableEffect(source, spot.pane) {
        val id = spot.pane!!
        val dirty: () -> Unit = { surface.view?.paneDirty() }
        state.core.watchPane(id, dirty)
        dirty()
        onDispose { state.core.unwatchPane(id, dirty) }
    }
}

/** What's in a pane, drawn once. */
@Composable
private fun Still(source: PaneSource?, look: StageLook) = AndroidView(
    { TerminalView(it).apply { still = true } },
    Modifier.fillMaxSize(),
    update = { view ->
        view.apply(look.options, look.fonts)
        view.show(source)
    },
    onRelease = { it.show(null) },
)

/** A pane that isn't here yet, or can't be. */
@Composable
fun Waiting(spot: PaneSpot, host: HostView?, onConnect: () -> Unit = {}, onHost: () -> Unit = {}) {
    val phase = host?.phase
    Column(
        Modifier.fillMaxSize().background(goatty.bg.c).padding(20.dp), Arrangement.spacedBy(10.dp, Alignment.CenterVertically), Alignment.CenterHorizontally,
    ) {
        ProgramTile(spot.icon, 52.dp)
        Text(spot.label(), color = goatty.text.c, style = MaterialTheme.typography.titleMedium, maxLines = 2, overflow = TextOverflow.Ellipsis, textAlign = TextAlign.Center)
        val name = host?.host?.label.orEmpty()
        when {
            phase == Phase.Connected || phase == Phase.Connecting || phase is Phase.Reconnecting -> Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                Spinner(16.dp)
                Body(if (phase == Phase.Connected) "Opening" else "Connecting to $name", goatty.muted.c)
            }
            else -> {
                Body(listOfNotNull(name.ifEmpty { null }, host?.words()).joinToString(": "), goatty.muted.c)
                if (phase == Phase.Idle || phase is Phase.Failed || phase is Phase.NeedsUser) QuietButton("Connect", R.drawable.ic_plug, onClick = onConnect)
                if (phase is Phase.Failed || phase is Phase.NeedsDaemon || phase is Phase.Installing) QuietButton("Show the host", R.drawable.ic_server, onClick = onHost)
            }
        }
    }
}

/** What moves a floating pane, and what else can be done with it. */
@Composable
private fun WindowBar(state: AppState, term: TerminalState, tab: TabView, spot: PaneSpot, whole: IntRect, at: IntRect?) {
    val now by rememberUpdatedState(at)
    fun then(what: () -> Unit) = { state.act(WorkspaceAction.FocusPane(tab.id, spot.session)); what() }
    Row(
        Modifier.fillMaxWidth().height(if (at == null) 44.dp else 36.dp).then(
            if (at == null) Modifier else Modifier.pointerInput(spot.session, whole) {
                var x = 0f
                var y = 0f
                fun put(done: Boolean) {
                    val r = now ?: return
                    val left = x.coerceIn(0f, (whole.width - r.width).coerceAtLeast(0).toFloat())
                    val top = y.coerceIn(0f, (whole.height - r.height).coerceAtLeast(0).toFloat())
                    state.act(WorkspaceAction.PlaceFloating(tab.id, spot.session, Area(left / whole.width, top / whole.height, r.width.toFloat() / whole.width, r.height.toFloat() / whole.height), done))
                }
                detectDragGestures(onDragStart = { now?.let { x = it.left.toFloat(); y = it.top.toFloat() } }, onDragEnd = { put(true) }, onDragCancel = { put(true) }) { change, by ->
                    change.consume()
                    x += by.x
                    y += by.y
                    put(false)
                }
            },
        ).padding(start = 12.dp),
        Arrangement.spacedBy(8.dp), Alignment.CenterVertically,
    ) {
        ProgramMark(spot.icon)
        Text(spot.label(), Modifier.weight(1f), goatty.text.c, style = MaterialTheme.typography.labelLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
        IconAction(R.drawable.ic_window_minimize, "Minimize", onClick = then { state.act(WorkspaceAction.MinimizeFloating) })
        IconAction(R.drawable.ic_square_arrow_in_down_left, "Put it back into the tab", onClick = then { state.act(WorkspaceAction.FloatPane) })
        IconAction(R.drawable.ic_x, "Close", onClick = { term.closePane(spot) })
    }
}

/** Changes a floating pane's size. */
@Composable
private fun Corner(state: AppState, tab: TabView, spot: PaneSpot, at: IntRect, whole: IntRect) {
    val now by rememberUpdatedState(at)
    val side = with(LocalDensity.current) { 32.dp.roundToPx() }
    Box(
        Modifier.offset { IntOffset(at.right - side / 2, at.bottom - side / 2) }.size(32.dp).semantics { contentDescription = "Change the size" }.pointerInput(spot.session, whole) {
            var w = 0f
            var h = 0f
            val least = 120.dp.toPx()
            fun put(done: Boolean) {
                val r = now
                val wide = w.coerceIn(least, (whole.width - r.left).toFloat().coerceAtLeast(least))
                val high = h.coerceIn(least, (whole.height - r.top).toFloat().coerceAtLeast(least))
                state.act(WorkspaceAction.PlaceFloating(tab.id, spot.session, Area(r.left.toFloat() / whole.width, r.top.toFloat() / whole.height, wide / whole.width, high / whole.height), done))
            }
            detectDragGestures(onDragStart = { w = now.width.toFloat(); h = now.height.toFloat() }, onDragEnd = { put(true) }, onDragCancel = { put(true) }) { change, by ->
                change.consume()
                w += by.x
                h += by.y
                put(false)
            }
        },
        Alignment.Center,
    ) { Box(Modifier.size(12.dp).background(goatty.accent.c, MaterialTheme.shapes.extraSmall)) }
}

/** The line between panes: drag it, or tap twice for halves. */
@Composable
private fun Handle(state: AppState, tab: TabView, d: DividerView, w: Int, h: Int, across: (Float) -> Int) {
    val density = LocalDensity.current
    val reach = with(density) { 22.dp.roundToPx() }
    var held by remember { mutableStateOf(false) }
    val now by rememberUpdatedState(d)
    val at = if (d.upright) {
        IntRect(across(d.at) - reach / 2, (d.split.y * h).roundToInt(), across(d.at) + reach / 2, ((d.split.y + d.split.height) * h).roundToInt())
    } else {
        IntRect(across(d.split.x), (d.at * h).roundToInt() - reach / 2, across(d.split.x + d.split.width), (d.at * h).roundToInt() + reach / 2)
    }
    Box(
        Modifier.offset { IntOffset(at.left, at.top) }.size(with(density) { at.width.toDp() }, with(density) { at.height.toDp() })
            .semantics { contentDescription = "Divider" }
            .pointerInput(tab.id, w, h) { detectTapGestures(onDoubleTap = { state.act(WorkspaceAction.EqualizeSplit(tab.id, now.path)) }) }
            .pointerInput(tab.id, w, h) {
                var pos = 0f
                fun put(done: Boolean) {
                    val part = if (now.upright) (pos - now.split.x) / now.split.width else (pos - now.split.y) / now.split.height
                    state.act(WorkspaceAction.SetDivider(tab.id, now.path, now.index, part.coerceIn(0.02f, 0.98f), done))
                }
                detectDragGestures(
                    onDragStart = {
                        pos = now.at
                        held = true
                    },
                    onDragEnd = {
                        put(true)
                        held = false
                    },
                    onDragCancel = {
                        put(true)
                        held = false
                    },
                ) { change, by ->
                    change.consume()
                    pos += if (now.upright) by.x / w else by.y / h
                    put(false)
                }
            },
        Alignment.Center,
    ) {
        val color = if (held) goatty.accent.c else Color.Transparent
        if (d.upright) Box(Modifier.size(3.dp, with(density) { at.height.toDp() }).background(color)) else Box(Modifier.size(with(density) { at.width.toDp() }, 3.dp).background(color))
    }
}
