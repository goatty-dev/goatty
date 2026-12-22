package dev.goatty.mobile.ui.terminal

import android.content.res.Configuration
import android.view.inputmethod.InputMethodManager
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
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
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.FontFiles
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.InputMode
import dev.goatty.mobile.core.PaneLink
import dev.goatty.mobile.core.PaneView
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.terminal.PaneSource
import dev.goatty.mobile.terminal.TerminalOptions
import dev.goatty.mobile.terminal.TerminalStatus
import dev.goatty.mobile.terminal.TerminalView
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Dot
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.color
import dev.goatty.mobile.ui.hosts.label
import kotlin.math.roundToInt

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun TerminalScreen(state: AppState, paneId: ULong) {
    val core = state.core
    val context = LocalContext.current
    val panes by core.panes.collectAsStateWithLifecycle()
    val hosts by core.hosts.collectAsStateWithLifecycle()
    val settings by core.settings.collectAsStateWithLifecycle()
    val layout by core.keyLayout.collectAsStateWithLifecycle()
    val modifiers by core.modifiers.collectAsStateWithLifecycle()
    val source = remember(paneId) { core.app.pane(paneId)?.let(::PaneSource) }
    val pane = panes.find { it.id == paneId }
    if (source == null) {
        LaunchedEffect(paneId) { if (state.top == Screen.Terminal(paneId)) state.back() }
        return
    }
    val term = remember { TerminalState(state, context) }
    term.show(source, paneId)
    term.keyboardShown = WindowInsets.isImeVisible
    val accent = goatty.accent.toInt()
    val fonts = remember(settings.font, settings.fontFallbacks) { FontFiles.set(context, settings.font, settings.fontFallbacks) }
    val config = LocalConfiguration.current
    val hardware = config.keyboard == Configuration.KEYBOARD_QWERTY && config.hardKeyboardHidden == Configuration.HARDKEYBOARDHIDDEN_NO

    val window = LocalView.current
    DisposableEffect(Unit) {
        onDispose {
            if (state.top !is Screen.Terminal) context.getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(window.windowToken, 0)
        }
    }

    // A coding agent wants whole messages, not keys.
    val agent = pane?.report?.app
    LaunchedEffect(paneId, agent) { if (agent != null && settings.composerForAgents) term.composer = true }

    // In landscape above a keyboard, every line counts.
    val height = LocalWindowInfo.current.containerSize.height
    val ime = WindowInsets.ime
    val density = LocalDensity.current
    val roomy by remember(height, ime, density) { derivedStateOf { with(density) { (height - ime.getBottom(density)).toDp() } > 380.dp } }

    Column(Modifier.fillMaxSize().background(goatty.sidebar.c).windowInsetsPadding(WindowInsets.safeDrawing)) {
        Box(Modifier.weight(1f)) {
            Column(Modifier.fillMaxSize()) {
                if (roomy) {
                    Strip(
                        panes, paneId,
                        onBack = { state.back() }, onPane = { state.go(Screen.Terminal(it.id)) },
                        onNew = { term.newShell() }, onSessions = { term.sheet = Sheet.Sessions }, onMenu = { term.sheet = Sheet.Menu },
                    )
                }
                val host = hosts.find { it.host.id == pane?.hostId }
                if (pane != null) {
                    LinkBar(
                        pane, host,
                        onSignIn = { core.app.connect(pane.hostId) },
                        onClose = { state.closePane(paneId, false) },
                        onNew = { term.newShell() },
                        onClaim = {
                            source.claimSize()
                            term.view?.wrote()
                        },
                    )
                }
                Box(Modifier.weight(1f).fillMaxWidth()) {
                    val options = options(settings, term, accent)
                    AndroidView(
                        { TerminalView(it).apply { isFocusableInTouchMode = true } },
                        Modifier.fillMaxSize(),
                        update = { view ->
                            term.view = view
                            view.host = term
                            view.keepScreenOn = settings.keepScreenOn
                            view.apply(options, fonts)
                            view.show(source)
                        },
                        onRelease = {
                            it.show(null)
                            it.host = null
                            term.view = null
                        },
                    )
                    DisposableEffect(paneId) {
                        val dirty: () -> Unit = { term.view?.paneDirty() }
                        core.watchPane(paneId, dirty)
                        dirty()
                        onDispose { core.unwatchPane(paneId, dirty) }
                    }
                    LaunchedEffect(paneId) {
                        term.view?.requestFocus()
                        if (state.fresh == paneId) {
                            state.fresh = null
                            if (!hardware) term.onTap()
                        }
                    }
                    term.status?.let { Scrolling(it, onScrollTo = { to -> source.scrollTo(to) }, term) }
                    if (term.sizing > 0f) SizeSign(term.sizing, term.status, Modifier.align(Alignment.Center))
                }
            }
        }
        if (term.composer) {
            Composer(state, term, pane, settings.composerEnter)
        }
        if (!(hardware && settings.hideBarWithKeyboard)) {
            KeyBar(
                layout, if (roomy) pane?.let { core.app.programRow(it.process) } else null, modifiers, settings,
                onKey = { action, repeat -> term.press(action, repeat) },
                onModifier = { m, down, cancelled ->
                    if (down) core.app.modifierDown(m) else core.app.modifierUp(m, cancelled)
                    core.reread(dev.goatty.mobile.core.Topic.MODIFIERS)
                },
                keyboard = term.keyboardShown,
            )
        }
    }
    Sheets(term, pane, hosts, panes)
}

private fun options(s: Settings, term: TerminalState, accent: Int) = TerminalOptions(
    textSize = if (term.sizing > 0f) term.sizing else s.fontSize,
    lineHeight = s.lineHeight,
    ligatures = s.ligatures,
    padding = s.padding,
    cursorBlink = s.cursorBlink,
    composing = s.inputMode == InputMode.COMPOSING,
    pinchZoom = s.pinchZoom,
    swipe = s.swipeSessions,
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

/** The open sessions, as tabs. */
@Composable
fun Strip(
    panes: List<PaneView>,
    current: ULong,
    onBack: () -> Unit = {},
    onPane: (PaneView) -> Unit = {},
    onNew: () -> Unit = {},
    onSessions: () -> Unit = {},
    onMenu: () -> Unit = {},
) {
    val list = rememberLazyListState()
    LaunchedEffect(current, panes.size) {
        val at = panes.indexOfFirst { it.id == current }
        if (at >= 0) list.animateScrollToItem(at)
    }
    val names = tabNames(panes)
    Row(Modifier.fillMaxWidth().height(44.dp), verticalAlignment = Alignment.CenterVertically) {
        IconAction(R.drawable.ic_arrow_left, "Back", onClick = onBack)
        LazyRow(Modifier.weight(1f), list, horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
            itemsIndexed(panes, key = { _, p -> p.id.toLong() }) { i, p ->
                val on = p.id == current
                Row(
                    Modifier.height(34.dp).clip(MaterialTheme.shapes.small).background(if (on) goatty.control.c else Color.Transparent)
                        .combinedClickable(onLongClick = onSessions, onClick = { onPane(p) })
                        .semantics {
                            role = Role.Tab
                            selected = on
                        }
                        .padding(horizontal = 10.dp).widthIn(max = 200.dp),
                    Arrangement.spacedBy(7.dp), Alignment.CenterVertically,
                ) {
                    Dot(p.color(), 7.dp)
                    Text(
                        names[i], color = if (on) goatty.text.c else goatty.muted.c, maxLines = 1,
                        overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.labelLarge,
                    )
                }
            }
        }
        IconAction(R.drawable.ic_plus, "New shell", onClick = onNew)
        IconAction(R.drawable.ic_ellipsis, "Terminal menu", onClick = onMenu)
    }
}

/** Titles. Where several are the same, with the folder, and if that's the same too, with a number. */
internal fun tabNames(panes: List<PaneView>): List<String> {
    fun List<String>.told(more: (Int) -> String?): List<String> {
        val times = groupingBy { it }.eachCount()
        return mapIndexed { i, name -> if (times.getValue(name) > 1) listOfNotNull(name, more(i)).joinToString(" ") else name }
    }
    val folders = panes.map { it.title.ifBlank { it.process ?: "Shell" } }
        .told { i -> panes[i].cwd?.let { it.trimEnd('/').substringAfterLast('/').ifEmpty { "/" } } }
    return folders.told { i -> folders.take(i + 1).count { it == folders[i] }.toString() }
}

/** Anything about the connection the user should know. Nothing while all is well. */
@Composable
fun LinkBar(pane: PaneView, host: HostView?, onSignIn: () -> Unit = {}, onClose: () -> Unit = {}, onNew: () -> Unit = {}, onClaim: () -> Unit = {}) {
    val name = host?.host?.label ?: "the host"
    when (val link = pane.link) {
        PaneLink.Connected -> if (pane.watching) {
            Bar("Sized by another device", goatty.accentTone.back(), "Fit to phone", onClaim, detail = "${pane.cols} x ${pane.rows}")
        }
        PaneLink.Reconnecting -> {
            val why = (host?.phase as? Phase.Reconnecting)?.why
            Bar("Reconnecting to $name", goatty.warningTone.back(), busy = true, detail = why)
        }
        PaneLink.NeedsUser -> Bar("Sign in to $name again", goatty.warningTone.back(), "Sign in", onSignIn)
        is PaneLink.Lost -> Bar(link.why.ifEmpty { "This session is gone." }, goatty.dangerTone.back(), "Close", onClose)
        is PaneLink.Exited -> Bar("The shell ended" + (link.code?.let { " with code $it" } ?: ""), goatty.neutralTone.back(), "Close", onClose, "New shell", onNew)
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
private fun Scrolling(status: TerminalStatus, onScrollTo: (UInt) -> Unit, term: TerminalState) {
    if (status.offset <= 0) return
    Box(Modifier.fillMaxSize()) {
        Row(Modifier.align(Alignment.BottomCenter).padding(bottom = 10.dp), Arrangement.spacedBy(6.dp), Alignment.CenterVertically) {
            Round(R.drawable.ic_chevron_up, "Previous command") { term.jump(true) }
            Surface(
                { term.view?.scrollToBottom() }, shape = CircleShape, color = if (status.newOutput) goatty.accent.c else goatty.popover.c,
                contentColor = if (status.newOutput) goatty.onAccent.c else goatty.text.c, shadowElevation = 3.dp,
            ) {
                Row(Modifier.height(40.dp).padding(horizontal = 14.dp), Arrangement.spacedBy(6.dp), Alignment.CenterVertically) {
                    Glyph(R.drawable.ic_arrow_down, null, 16.dp, if (status.newOutput) goatty.onAccent.c else goatty.text.c)
                    Text(if (status.newOutput) "New output" else "Bottom", style = MaterialTheme.typography.labelLarge)
                }
            }
            Round(R.drawable.ic_chevron_down, "Next command") { term.jump(false) }
        }
        Scrollbar(status, onScrollTo, Modifier.align(Alignment.CenterEnd))
    }
}

@Composable
private fun Round(icon: Int, label: String, onClick: () -> Unit) {
    Surface(onClick, Modifier.size(40.dp), shape = CircleShape, color = goatty.popover.c, shadowElevation = 3.dp) {
        Box(contentAlignment = Alignment.Center) { Glyph(icon, label, 18.dp, goatty.text.c) }
    }
}

@Composable
private fun Scrollbar(status: TerminalStatus, onScrollTo: (UInt) -> Unit, modifier: Modifier) {
    BoxWithConstraints(modifier.fillMaxHeight().width(28.dp)) {
        val density = LocalDensity.current
        val track = with(density) { maxHeight.toPx() }
        val now by rememberUpdatedState(status)
        val thumb = maxOf(track * status.rows / (status.history + status.rows).coerceAtLeast(1), with(density) { 44.dp.toPx() }).coerceAtMost(track)
        val room = (track - thumb).coerceAtLeast(1f)
        val seat = room * (1f - status.offset.toFloat() / status.history.coerceAtLeast(1)).coerceIn(0f, 1f)
        var held by remember { mutableFloatStateOf(-1f) }
        val at = if (held >= 0f) held else seat
        Box(
            Modifier.offset { androidx.compose.ui.unit.IntOffset(0, at.roundToInt()) }.fillMaxWidth().height(with(density) { thumb.toDp() })
                .pointerInput(room) {
                    detectVerticalDragGestures(
                        onDragStart = { held = room * (1f - now.offset.toFloat() / now.history.coerceAtLeast(1)) },
                        onDragEnd = { held = -1f }, onDragCancel = { held = -1f },
                    ) { change, by ->
                        change.consume()
                        held = (held + by).coerceIn(0f, room)
                        // Not all the way down: the bar would go away under the finger.
                        onScrollTo(((1f - held / room) * now.history).roundToInt().coerceAtLeast(1).toUInt())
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
private fun SizeSign(size: Float, status: TerminalStatus?, modifier: Modifier) {
    Surface(modifier, MaterialTheme.shapes.medium, goatty.popover.c.copy(alpha = 0.94f), goatty.text.c, shadowElevation = 4.dp) {
        Column(Modifier.padding(18.dp, 10.dp), horizontalAlignment = Alignment.CenterHorizontally) {
            Text("${(size * 10).roundToInt() / 10f}", style = MaterialTheme.typography.headlineSmall)
            if (status != null) Text("${status.cols} x ${status.rows}", color = goatty.muted.c, style = MaterialTheme.typography.bodySmall)
        }
    }
}
