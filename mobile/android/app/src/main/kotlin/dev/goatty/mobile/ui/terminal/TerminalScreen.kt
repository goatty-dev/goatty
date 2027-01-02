package dev.goatty.mobile.ui.terminal

import android.content.res.Configuration
import android.graphics.Bitmap
import android.view.inputmethod.InputMethodManager
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.FailureKind
import dev.goatty.mobile.core.FontFiles
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.InputMode
import dev.goatty.mobile.core.Opening
import dev.goatty.mobile.core.PaneLink
import dev.goatty.mobile.core.PaneView
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.Resume
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.core.TabLook
import dev.goatty.mobile.core.TabView
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.terminal.CellMeasure
import dev.goatty.mobile.terminal.TerminalOptions
import dev.goatty.mobile.terminal.TerminalStatus
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.AskForNotifications
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.IconTile
import dev.goatty.mobile.ui.LocalWindow
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.copy
import dev.goatty.mobile.ui.front
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.DEMO
import dev.goatty.mobile.ui.hosts.HostTile
import dev.goatty.mobile.ui.hosts.busy
import dev.goatty.mobile.ui.hosts.color
import dev.goatty.mobile.ui.hosts.icon
import dev.goatty.mobile.ui.hosts.label
import dev.goatty.mobile.ui.hosts.nameOf
import dev.goatty.mobile.ui.hosts.of
import dev.goatty.mobile.ui.hosts.words
import dev.goatty.mobile.ui.label
import dev.goatty.mobile.ui.setup.FillPanel
import dev.goatty.mobile.ui.setup.SnippetActions
import dev.goatty.mobile.ui.setup.SnippetPicker
import dev.goatty.mobile.ui.setup.action
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun TerminalScreen(state: AppState) {
    val core = state.core
    val context = LocalContext.current
    val workspace by core.workspace.collectAsStateWithLifecycle()
    val opening by core.opening.collectAsStateWithLifecycle()
    val panes by core.panes.collectAsStateWithLifecycle()
    val hosts by core.hosts.collectAsStateWithLifecycle()
    val settings by core.settings.collectAsStateWithLifecycle()
    val layout by core.keyLayout.collectAsStateWithLifecycle()
    val modifiers by core.modifiers.collectAsStateWithLifecycle()
    val term = remember { TerminalState(state, context) }
    DisposableEffect(term) {
        state.terminal = term
        onDispose {
            if (state.terminal === term) state.terminal = null
            state.due = null
        }
    }
    term.keyboardShown = WindowInsets.isImeVisible
    val accent = goatty.accent.toInt()
    val fonts = remember(settings.font, settings.fontFallbacks) { FontFiles.set(context, settings.font, settings.fontFallbacks) }
    val config = LocalConfiguration.current
    val hardware = config.keyboard == Configuration.KEYBOARD_QWERTY && config.hardKeyboardHidden == Configuration.HARDKEYBOARDHIDDEN_NO
    val root = LocalView.current
    DisposableEffect(Unit) {
        onDispose {
            if (state.top != Screen.Terminal) context.getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(root.windowToken, 0)
        }
    }

    val ws = workspace
    val tab = ws?.tabs?.find { it.id == ws.active } ?: ws?.tabs?.firstOrNull()
    val way = opening
    // Another workspace that's still open isn't what was asked for.
    val arriving = way != null && (ws == null || tab == null || ws.hosts.none { it.hostId == way.hostId })
    // What was on screen is over: closed, or ended while the app was away.
    LaunchedEffect(ws == null, way == null) {
        if (way != null) return@LaunchedEffect
        val note = withContext(Dispatchers.IO) { core.app.takeNote() }
        if (note != null) state.say(note)
        if (ws == null && state.top == Screen.Terminal) state.back()
    }

    val front = tab?.front
    val pane = panes.find { it.id == front?.pane }
    // A coding agent wants whole messages, not keys.
    val agent = pane?.report?.app
    LaunchedEffect(front?.hostId, front?.session, agent) { if (agent != null && settings.composerForAgents) term.composer = true }
    // The place of last time is there, and live.
    LaunchedEffect(pane?.link) { if (pane?.link == PaneLink.Connected) state.resuming = null }

    LaunchedEffect(state.due, arriving, pane?.link) {
        val due = state.due ?: return@LaunchedEffect
        if (arriving || pane?.link != PaneLink.Connected) return@LaunchedEffect
        // A shell that just started has yet to show its prompt.
        delay(400)
        state.due = null
        term.onAction(due)
    }

    val window = LocalWindow.current
    // In landscape above a keyboard, every line counts.
    val height = LocalWindowInfo.current.containerSize.height
    val ime = WindowInsets.ime
    val density = LocalDensity.current
    val free by remember(height, ime, density) { derivedStateOf { with(density) { (height - ime.getBottom(density)).toDp() } } }
    val roomy by remember(height, ime, density) { derivedStateOf { with(density) { (height - ime.getBottom(density)).toDp() } > 380.dp } }
    val options = options(settings, term, accent)
    val measure = remember(options.textSize, options.lineHeight, options.padding, options.minColumns, fonts, density) { CellMeasure(context, options, fonts) }
    val hinge = window.hinge
    val desk = hinge?.takeIf { !it.upright && it.halfOpen }

    Column(Modifier.fillMaxSize().background(goatty.sidebar.c).windowInsetsPadding(WindowInsets.safeDrawing)) {
        if (ws == null || tab == null || arriving) {
            Arriving(state, way, hosts, Modifier.weight(1f))
        } else {
            val bar = remember(state, term) { barActions(state, term) }
            // A window with a fold in the middle has a half to spare when the tab isn't split there.
            val half = hinge?.takeIf { it.upright && tab.dividers.none { d -> d.path.isEmpty() && d.upright } }
            val aside = half != null || (window.wide && settings.tabLook == TabLook.SIDEBAR)
            val alone = settings.hideSingleTab && ws.tabs.size < 2 && ws.elsewhere.isEmpty()
            if (roomy && !aside && !alone) TabBar(ws, tab.id, hosts, settings, term.folded, window, splitMap = !(window.wide && !tab.zoomed), act = bar, pager = term.pager)
            Row(if (desk == null) Modifier.weight(1f) else Modifier.weight(1f, fill = true)) {
                if (aside && !alone) {
                    SideTabs(
                        ws, tab.id, hosts, settings, term.folded, bar, term.pager,
                        width = half?.let { with(density) { it.bounds.left.toDp() } }, collapsed = settings.sidebarCollapsed && half == null,
                        onWidth = { w -> state.run({ core.change { it.copy(sidebarWidth = w) } }) }, onCollapse = { term.onAction("toggle_tab_sidebar") },
                    )
                    if (half != null) Spacer(Modifier.width(with(density) { half.bounds.width.toDp() }))
                }
                BoxWithConstraints(Modifier.weight(1f).fillMaxHeight()) {
                    val (w, h) = constraints.maxWidth to constraints.maxHeight
                    val splits = window.wide || (window.low && tab.panes.filter { !it.floating }.all { measure.columns((it.area.width * w).toInt()) >= LEAST_COLUMNS })
                    val side = splits && tab.panes.size > 1 && !tab.zoomed
                    val area = measure.size(w, h)
                    // What's over the bottom for a moment doesn't change the size of anything.
                    if (term.picking == null) LaunchedEffect(area, splits) {
                        // Once, when the window has settled: every size is a new one for the shell.
                        delay(120)
                        state.run({ core.app.setArea(area, splits) })
                    }
                    // Programs stay wide only where a pane has the screen for itself.
                    val look = StageLook(settings, if (side) options.copy(minColumns = 0) else options, fonts)
                    Stage(state, term, tab, ws.tabs, hosts, panes, look, splits)
                    if (way != null) Going(way, hosts, Modifier.align(Alignment.TopCenter)) { state.run({ core.app.stopOpening() }) }
                    val resume = state.resuming
                    if (resume != null && pane?.link != PaneLink.Connected) Returning(state, resume, hosts)
                }
            }
            if (desk != null) Spacer(Modifier.height(with(density) { desk.bounds.height.toDp() }))
        }
        val below: @Composable () -> Unit = below@{
            if (term.picking != null && !arriving) {
                Pickings(state, term, pane, if (free < 380.dp) free - 60.dp else free * 0.56f, hardware)
                return@below
            }
            if (term.composer && !arriving) Composer(state, term, pane, settings.composerEnter)
            if (!arriving && tab != null && !(hardware && settings.hideBarWithKeyboard)) {
                KeyBar(
                    layout, if (roomy && !window.low) pane?.let { core.app.programRow(it.process) } else null, modifiers,
                    if (window.low) settings.copy(keyHeight = minOf(settings.keyHeight, 40f)) else settings,
                    onKey = { action, repeat -> term.press(action, repeat) },
                    onModifier = { m, down, cancelled ->
                        if (down) core.app.modifierDown(m) else core.app.modifierUp(m, cancelled)
                        core.reread(Topic.MODIFIERS)
                    },
                    keyboard = term.keyboardShown,
                    on = if (term.composer) setOf("composer") else emptySet(),
                )
            }
        }
        // Half open on a table: the terminal stands, keys and keyboard lie in front of it.
        if (desk != null) {
            // With the keyboard open its keys stay right above it.
            val keyboard = WindowInsets.ime.getBottom(density)
            val edge = maxOf(keyboard, WindowInsets.navigationBars.getBottom(density))
            Column(Modifier.heightIn(min = with(density) { (height - desk.bounds.bottom - edge).coerceAtLeast(0).toDp() }), if (keyboard > 0) Arrangement.Bottom else Arrangement.Top) { below() }
        } else {
            below()
        }
    }
    val real = pane?.link == PaneLink.Connected && front?.hostId != DEMO
    AskForNotifications(state, ready = real && term.sheet == null && state.asking == null && state.finder == null && !arriving)
    if (tab != null && ws != null) Sheets(term, ws, tab, pane, hosts, panes)
}

/** Snippets and commands with blanks, in the key bar's place. */
@Composable
private fun Pickings(state: AppState, term: TerminalState, pane: PaneView?, room: Dp, hardware: Boolean) {
    val setups by state.core.setups.collectAsStateWithLifecycle()
    val context = LocalContext.current
    when (val p = term.picking) {
        null -> {}
        Picking.Snippets -> {
            // Whoever was typing goes on typing.
            val typing = remember { term.keyboardShown || hardware }
            SnippetPicker(
                setups[term.focused.host], room, typing,
                SnippetActions(
                    pick = { if (it.missing.isEmpty()) term.useSnippet(it.plugin, it.id) else state.say("${it.missing.first()} isn't installed there.") },
                    copy = {
                        context.copy(it.line.joinToString("") { part -> if (part.blank != null) "{${part.blank}}" else part.text })
                        term.pick(null)
                    },
                    edit = {
                        state.setupHost = term.focused.host
                        state.go(Screen.EditSnippet(it.plugin, it.id))
                    },
                    pin = { term.pin(it.title.take(14).trim(), it.action) },
                    new = {
                        state.setupHost = term.focused.host
                        state.go(Screen.EditSnippet("", ""))
                    },
                    saveTyped = term::saveTyped.takeIf { pane?.lineEditing == true },
                    close = { term.pick(null) },
                ),
            )
        }
        is Picking.Fill -> FillPanel(
            p.filling, pane?.cwd, room, onBack = { term.pick(if (p.back) Picking.Snippets else null) }, onClose = { term.pick(null) },
        ) { answers, run -> term.place(p.filling, answers, run) }
    }
}

/** A pane next to others needs at least this many, or it's shown alone. */
private const val LEAST_COLUMNS = 40

/** Nothing to show yet: where it's going, and why that takes a while. */
@Composable
private fun Arriving(state: AppState, way: Opening?, hosts: List<HostView>, modifier: Modifier) {
    val host = hosts.of(way?.hostId)
    LaunchedEffect(host?.phase) {
        val p = host?.phase
        if (p !is Phase.NeedsDaemon && p !is Phase.Installing && p !is Phase.Failed && p !is Phase.NeedsUser) return@LaunchedEffect
        // It may still be what happened last time.
        delay(400)
        state.showHost(host.host.id)
    }
    ArrivingPage(host?.let { hosts.nameOf(it.host) }.orEmpty(), host, way, modifier, onBack = { state.back() }, onAgain = { state.goTo(Screen.Home) })
}

@Composable
fun ArrivingPage(name: String, host: HostView?, way: Opening?, modifier: Modifier = Modifier, onBack: () -> Unit = {}, onAgain: () -> Unit = {}) {
    val error = way?.error
    Column(modifier.fillMaxSize().background(goatty.bg.c)) {
        IconAction(R.drawable.ic_arrow_left, "Back", goatty.text.c, onClick = onBack)
        Column(Modifier.weight(1f).fillMaxWidth().padding(24.dp), Arrangement.spacedBy(14.dp, Alignment.CenterVertically), Alignment.CenterHorizontally) {
            if (error != null) {
                IconTile(R.drawable.ic_circle_x, goatty.danger.c, 56.dp)
                Text(error, color = goatty.text.c, style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
                QuietButton("Other places", R.drawable.ic_house, onClick = onAgain)
                return@Column
            }
            if (host != null) HostTile(host, 56.dp, state = false) else IconTile(R.drawable.ic_server, size = 56.dp)
            if (name.isNotEmpty()) Text(name, color = goatty.text.c, style = MaterialTheme.typography.titleLarge)
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                Spinner(16.dp)
                Text(if (host?.phase == Phase.Connected) "Opening" else "Connecting", color = goatty.muted.c, style = MaterialTheme.typography.bodyMedium)
            }
        }
    }
}

/** Something else is on its way into what's on screen. */
@Composable
private fun Going(way: Opening, hosts: List<HostView>, modifier: Modifier, onStop: () -> Unit) {
    val name = hosts.of(way.hostId)?.let { hosts.nameOf(it.host) } ?: "the host"
    Surface(modifier.padding(8.dp), MaterialTheme.shapes.medium, goatty.popover.c, goatty.text.c, shadowElevation = 4.dp) {
        Row(Modifier.padding(start = 14.dp), Arrangement.spacedBy(10.dp), Alignment.CenterVertically) {
            if (way.error == null) Spinner(14.dp) else Glyph(R.drawable.ic_circle_x, null, 16.dp, goatty.danger.c)
            Text(way.error ?: if (way.newShell) "New shell on $name" else "Connecting to $name", Modifier.weight(1f, fill = false), style = MaterialTheme.typography.bodyMedium)
            TextButton(onStop) { Text(if (way.error == null) "Cancel" else "Close") }
        }
    }
}

/** What was on screen when the app was left, until it's live again. */
@Composable
private fun Returning(state: AppState, resume: Resume, hosts: List<HostView>) {
    val picture by produceState<Bitmap?>(null) { value = withContext(Dispatchers.IO) { lastScreen(state.core) } }
    val slow by produceState(false) {
        delay(4_000)
        value = true
    }
    val host = hosts.of(resume.hostId)
    Box(Modifier.fillMaxSize()) {
        picture?.let {
            Image(it.asImageBitmap(), null, Modifier.fillMaxSize().background(goatty.bg.c), Alignment.TopStart, ContentScale.None, alpha = 0.6f)
        }
        ReturningBar(
            host?.let { hosts.nameOf(it.host) } ?: resume.name, host, slow, Modifier.align(Alignment.BottomCenter),
            onAgain = { state.core.app.connect(resume.hostId) }, onHost = { state.showHost(resume.hostId) }, onElsewhere = { state.goTo(Screen.Home) },
        )
    }
}

@Composable
fun ReturningBar(name: String, host: HostView?, slow: Boolean, modifier: Modifier = Modifier, onAgain: () -> Unit = {}, onHost: () -> Unit = {}, onElsewhere: () -> Unit = {}) {
    val stuck = host != null && !host.busy && host.phase != Phase.Connected
    val phase = host?.phase
    // Trying again gives the same answer until something is done about it there.
    val there = phase is Phase.NeedsDaemon || phase is Phase.Failed && phase.kind != FailureKind.NETWORK
    Surface(modifier.padding(12.dp).widthIn(max = 480.dp), MaterialTheme.shapes.large, goatty.popover.c, goatty.text.c, shadowElevation = 6.dp) {
        Column(Modifier.fillMaxWidth().padding(16.dp), Arrangement.spacedBy(12.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
                if (stuck) Glyph(R.drawable.ic_unlink, null, 18.dp, goatty.warning.c) else Spinner(16.dp)
                Text(if (stuck) "$name: ${host.words()}" else "Connecting to $name", style = MaterialTheme.typography.bodyLarge)
            }
            if (slow || stuck) Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (there) QuietButton("Show the host", R.drawable.ic_server, onClick = onHost) else QuietButton("Try again", R.drawable.ic_refresh, onClick = onAgain)
                QuietButton("Other places", R.drawable.ic_house, onClick = onElsewhere)
            }
        }
    }
}

private fun options(s: Settings, term: TerminalState, accent: Int) = TerminalOptions(
    textSize = if (term.sizing > 0f) term.sizing else s.fontSize,
    lineHeight = s.lineHeight,
    ligatures = s.ligatures,
    padding = s.padding,
    cursorBlink = s.cursorBlink,
    composing = s.inputMode == InputMode.COMPOSING,
    incognito = s.incognitoKeyboard,
    pinchZoom = s.pinchZoom,
    swipe = s.swipeSessions || s.swipePanes,
    minColumns = s.minColumns.toInt(),
    touchProgram = term.touchProgram,
    haptics = s.haptics,
    autoCopy = s.autoCopy,
    scrollLines = s.scrollLines.toInt(),
    touchpadSpeed = s.touchpadSpeed.toInt(),
    menuClick = s.menuClick,
    middleClickPastes = s.middleClickPastes,
    linkMouse = s.linkMouse,
    accent = accent,
    stats = s.showStats,
)

/** Titles. Where several are the same, with the folder, and if that's the same too, with a number. */
internal fun tabNames(tabs: List<TabView>): List<String> {
    fun List<String>.told(more: (Int) -> String?): List<String> {
        val times = groupingBy { it }.eachCount()
        return mapIndexed { i, name -> if (times.getValue(name) > 1) listOfNotNull(name, more(i)).joinToString(" ") else name }
    }
    val folders = tabs.map { it.label }
        .told { i -> tabs[i].front?.cwd?.let { it.trimEnd('/').substringAfterLast('/').ifEmpty { "/" } } }
    return folders.told { i -> folders.take(i + 1).count { it == folders[i] }.toString() }
}

/** Anything about the connection the user should know. Nothing while all is well. */
@Composable
fun LinkBar(pane: PaneView, host: HostView?, onSignIn: () -> Unit = {}, onClose: () -> Unit = {}, onNew: () -> Unit = {}, onClaim: () -> Unit = {}, offline: Boolean = false) {
    val name = host?.host?.label ?: "the host"
    // Neither the host's fault nor anything to wait for: it's back as soon as the phone is.
    if (offline && (pane.link == PaneLink.Connected || pane.link == PaneLink.Reconnecting)) return Bar("This phone is offline", goatty.warningTone.back())
    when (val link = pane.link) {
        PaneLink.Connected -> if (pane.watching) {
            Bar("Sized by another device", goatty.accentTone.back(), if (LocalWindow.current.wide) "Fit to screen" else "Fit to phone", onClaim, detail = "${pane.cols} x ${pane.rows}")
        }
        PaneLink.Reconnecting -> {
            val why = (host?.phase as? Phase.Reconnecting)?.why
            Bar("Reconnecting to $name", goatty.warningTone.back(), busy = true, detail = why)
        }
        PaneLink.NeedsUser -> Bar("Sign in to $name again", goatty.warningTone.back(), "Sign in", onSignIn)
        is PaneLink.Lost -> Bar(link.why.ifEmpty { "This session is gone." }, goatty.dangerTone.back(), "Close", onClose)
        is PaneLink.Exited -> Bar(link.code?.let { "Ended with code $it" } ?: "The shell ended", goatty.neutralTone.back(), "Close", onClose, "New shell", onNew)
    }
}

private fun dev.goatty.mobile.core.Tone.back() = container.c

@Composable
private fun Bar(
    text: String,
    color: Color,
    action: String? = null,
    onAction: () -> Unit = {},
    second: String? = null,
    onSecond: () -> Unit = {},
    busy: Boolean = false,
    detail: String? = null,
) {
    Row(
        Modifier.fillMaxWidth().background(color).heightIn(min = 40.dp).padding(start = 14.dp, end = 4.dp),
        Arrangement.spacedBy(8.dp), Alignment.CenterVertically,
    ) {
        if (busy) Spinner(14.dp)
        Column(Modifier.weight(1f).padding(vertical = 6.dp)) {
            Text(text, color = goatty.text.c, style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
            if (!detail.isNullOrEmpty()) Text(detail, color = goatty.muted.c, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        if (second != null) TextButton(onSecond) { Text(second) }
        if (action != null) TextButton(onAction) { Text(action) }
    }
}

/** What's there while looking at older output: a way back, commands, and a scrollbar. */
@Composable
fun Scrolling(status: TerminalStatus, surface: TermSlot, term: TerminalState) {
    if (status.offset <= 0) return
    Box(Modifier.fillMaxSize()) {
        Row(Modifier.align(Alignment.BottomCenter).padding(bottom = 10.dp), Arrangement.spacedBy(6.dp), Alignment.CenterVertically) {
            Round(R.drawable.ic_chevron_up, "Previous command") { term.jump(true) }
            Surface(
                { surface.view?.scrollToBottom() }, shape = CircleShape, color = if (status.newOutput) goatty.accent.c else goatty.popover.c,
                contentColor = if (status.newOutput) goatty.onAccent.c else goatty.text.c, shadowElevation = 3.dp,
            ) {
                Row(Modifier.height(40.dp).padding(horizontal = 14.dp), Arrangement.spacedBy(6.dp), Alignment.CenterVertically) {
                    Glyph(R.drawable.ic_arrow_down, null, 16.dp, if (status.newOutput) goatty.onAccent.c else goatty.text.c)
                    Text(if (status.newOutput) "New output" else "Bottom", style = MaterialTheme.typography.labelLarge)
                }
            }
            Round(R.drawable.ic_chevron_down, "Next command") { term.jump(false) }
        }
        Scrollbar(status, { surface.view?.scrollTo(it) }, Modifier.align(Alignment.CenterEnd))
    }
}

@Composable
private fun Round(icon: Int, label: String, onClick: () -> Unit) {
    Surface(onClick, Modifier.size(40.dp), shape = CircleShape, color = goatty.popover.c, shadowElevation = 3.dp) {
        Box(contentAlignment = Alignment.Center) { Glyph(icon, label, 18.dp, goatty.text.c) }
    }
}

@Composable
private fun Scrollbar(status: TerminalStatus, onScrollTo: (Int) -> Unit, modifier: Modifier) {
    BoxWithConstraints(modifier.fillMaxHeight().width(28.dp)) {
        val density = LocalDensity.current
        val track = with(density) { maxHeight.toPx() }
        val now by rememberUpdatedState(status)
        val thumb = maxOf(track * status.rows / (status.history + status.rows).coerceAtLeast(1), with(density) { 44.dp.toPx() }).coerceAtMost(track)
        val room = (track - thumb).coerceAtLeast(1f)
        val seat = room * (1f - status.offset.toFloat() / status.history.coerceAtLeast(1)).coerceIn(0f, 1f)
        var held by remember { mutableFloatStateOf(-1f) }
        val at = if (held >= 0f) held else seat
        // Not all the way down: the bar would go away under the finger.
        fun go() = onScrollTo(((1f - held / room) * now.history).roundToInt().coerceAtLeast(1))
        // Held over lines that weren't here yet: they come while it waits there.
        LaunchedEffect(status.history, status.offset) { if (held >= 0f) go() }
        Box(
            Modifier.offset { androidx.compose.ui.unit.IntOffset(0, at.roundToInt()) }.fillMaxWidth().height(with(density) { thumb.toDp() })
                .pointerInput(room) {
                    detectVerticalDragGestures(
                        onDragStart = { held = room * (1f - now.offset.toFloat() / now.history.coerceAtLeast(1)) },
                        onDragEnd = { held = -1f }, onDragCancel = { held = -1f },
                    ) { change, by ->
                        change.consume()
                        held = (held + by).coerceIn(0f, room)
                        go()
                    }
                }
                .semantics { contentDescription = "Scrollbar" },
        ) {
            Box(
                Modifier.align(Alignment.CenterEnd).padding(end = 3.dp).width(if (held >= 0f) 8.dp else 4.dp).fillMaxHeight()
                    .background(goatty.muted.c.copy(alpha = if (held >= 0f) 0.9f else 0.55f), CircleShape),
            )
        }
    }
}

@Composable
fun SizeSign(size: Float, status: TerminalStatus?, modifier: Modifier) {
    Surface(modifier, MaterialTheme.shapes.medium, goatty.popover.c.copy(alpha = 0.94f), goatty.text.c, shadowElevation = 4.dp) {
        Column(Modifier.padding(18.dp, 10.dp), horizontalAlignment = Alignment.CenterHorizontally) {
            Text("${(size * 10).roundToInt() / 10f}", style = MaterialTheme.typography.headlineSmall)
            if (status != null) Text("${status.cols} x ${status.rows}", color = goatty.muted.c, style = MaterialTheme.typography.bodySmall)
        }
    }
}
