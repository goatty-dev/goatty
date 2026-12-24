package dev.goatty.mobile.ui.setup

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.HostSetup
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.Saving
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.core.SetupState
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Asking
import dev.goatty.mobile.ui.Choice
import dev.goatty.mobile.ui.Empty
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Notice
import dev.goatty.mobile.ui.Option
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.HostTile
import dev.goatty.mobile.ui.hosts.busy
import dev.goatty.mobile.ui.hosts.nameOf
import dev.goatty.mobile.ui.hosts.words
import dev.goatty.mobile.ui.words
import kotlinx.coroutines.delay

/** The host whose shells the settings are about, and what's known of them. */
@Composable
fun rememberSetup(state: AppState): Pair<HostView?, HostSetup?> {
    val hosts by state.core.hosts.collectAsStateWithLifecycle()
    val setups by state.core.setups.collectAsStateWithLifecycle()
    val host = hosts.find { it.host.id == state.setupHost }
    val id = host?.host?.id
    LaunchedEffect(id, host?.phase == Phase.Connected) { if (id != null) state.edit { state.core.app.loadSetup(id) } }
    return host to setups[id]
}

/**
 * A page about the shells of one host. It's the same on all of them: which
 * host, what stands in the way, and one place that says what became of a
 * change. Changes count at once; there's nothing to apply.
 */
@Composable
fun HostPage(
    state: AppState,
    title: String,
    actions: @Composable RowScope.(HostSetup) -> Unit = {},
    top: (@Composable () -> Unit)? = null,
    /** It leads further into a page that says which host already. */
    inner: Boolean = false,
    scroll: Boolean = true,
    /** There's something to see on a host without goatty too. */
    plain: Boolean = false,
    content: @Composable ColumnScope.(HostSetup) -> Unit,
) {
    val (host, setup) = rememberSetup(state)
    val hosts by state.core.hosts.collectAsStateWithLifecycle()
    val ready = setup != null && (setup.state == SetupState.Ready || (plain && setup.state == SetupState.Plain))
    Box(Modifier.fillMaxSize()) {
        Page(title, { state.back() }, scroll = scroll || !ready, list = !scroll && ready, top = top.takeIf { ready }, actions = { if (setup != null && ready) actions(setup) }) {
            if (hosts.isEmpty()) {
                Empty(R.drawable.ic_server, "No host yet", "These settings belong to a computer you connect to.") { PrimaryButton("Add a host", R.drawable.ic_plus) { state.go(Screen.AddHost) } }
                return@Page
            }
            if (!inner && hosts.size > 1 && host != null) HostChoice(host, hosts) { state.setupHost = it }
            if (setup == null || host == null || !ready) {
                NotReady(state, host, setup)
                return@Page
            }
            if (setup.problems.isNotEmpty() && !inner) Notice(goatty.warningTone, "Some settings there couldn't be read", setup.problems.joinToString("\n"), R.drawable.ic_triangle_alert)
            content(setup)
            if (scroll) Spacer(Modifier.height(56.dp))
        }
        if (setup != null) Saved(setup, state, Modifier.align(Alignment.BottomCenter))
    }
}

@Composable
private fun HostChoice(host: HostView, hosts: List<HostView>, onPick: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Group {
        Box {
            Item("On ${hosts.nameOf(host.host)}", leading = { HostTile(host, 32.dp) }, onClick = { open = true }, trailing = {
                Glyph(R.drawable.ic_chevrons_up_down, null, 16.dp, goatty.faint.c, Modifier.padding(end = 6.dp))
            })
            if (open) Choice("Settings of", hosts.map { Option(it.host.id, hosts.nameOf(it.host), it.words()) }, host.host.id, { open = false }, anchored = true, onPick)
        }
    }
}

@Composable
private fun NotReady(state: AppState, host: HostView?, setup: HostSetup?) {
    val hosts by state.core.hosts.collectAsStateWithLifecycle()
    val name = host?.let { hosts.nameOf(it.host) } ?: "The host"
    val id = host?.host?.id ?: return
    val phase = host.phase
    when (val at = setup?.state) {
        is SetupState.Failed -> Empty(R.drawable.ic_circle_x, "Couldn't read the settings", at.why) { QuietButton("Try again", R.drawable.ic_refresh) { state.edit { state.core.app.loadSetup(id) } } }
        SetupState.Plain -> Empty(R.drawable.ic_package, "goatty isn't on $name", "Once it is, you can set up its shells from here.") { QuietButton("Show the host", R.drawable.ic_server) { state.go(Screen.Host(id)) } }
        else -> when {
            host.busy || phase == Phase.Connected || at == SetupState.Loading -> Column(Modifier.fillMaxWidth().padding(vertical = 64.dp), Arrangement.spacedBy(14.dp), Alignment.CenterHorizontally) {
                Spinner(24.dp)
                Text(if (phase == Phase.Connected) "Asking $name" else "Connecting to $name", color = goatty.muted.c, style = MaterialTheme.typography.bodyMedium)
            }
            phase is Phase.Failed || phase is Phase.NeedsDaemon || phase is Phase.NeedsUser -> Empty(R.drawable.ic_unlink, "$name isn't connected", host.words()) {
                PrimaryButton("Show the host", R.drawable.ic_server) { state.go(Screen.Host(id)) }
            }
            else -> Empty(R.drawable.ic_plug, "$name isn't connected", "Its settings are kept there.") { PrimaryButton("Connect", R.drawable.ic_plug) { state.run({ state.core.app.connect(id) }) } }
        }
    }
}

/** What became of a change is told for a while, on whatever page the user is by then. */
@Composable
fun SavedFades(state: AppState) {
    val setups by state.core.setups.collectAsStateWithLifecycle()
    for (s in setups.values) if (s.saving == Saving.Done) key(s.hostId) {
        LaunchedEffect(Unit) {
            delay(8_000)
            state.edit { state.core.app.setupSeen(s.hostId) }
        }
    }
}

/** What became of the last change. It goes away by itself, but not while something is wrong. */
@Composable
private fun Saved(setup: HostSetup, state: AppState, modifier: Modifier) {
    val saving = setup.saving
    val app = state.core.app
    val id = setup.hostId
    // While it goes away it still says what it said.
    var last by remember { mutableStateOf<Saving>(Saving.Not) }
    if (saving != Saving.Not) last = saving
    AnimatedVisibility(saving != Saving.Not, modifier, fadeIn() + slideInVertically { it / 2 }, fadeOut() + slideOutVertically { it / 2 }) {
        SavedBar(
            last, setup.canUndo && saving != Saving.Now,
            onUndo = { state.edit { app.undoSetup(id) } }, onRetry = { state.edit { app.retrySetup(id) } }, onReload = {
                state.reloadShells(id)
                state.edit { app.setupSeen(id) }
            },
        )
    }
}

@Composable
fun SavedBar(saving: Saving, undo: Boolean, onUndo: () -> Unit = {}, onRetry: () -> Unit = {}, onReload: () -> Unit = {}) {
    val failed = saving as? Saving.Failed
    Box(Modifier.windowInsetsPadding(WindowInsets.safeDrawing).padding(12.dp).semantics { liveRegion = LiveRegionMode.Polite }) {
        Surface(Modifier.widthIn(max = 560.dp), MaterialTheme.shapes.large, goatty.toast.c, goatty.text.c, shadowElevation = 6.dp) {
            Row(Modifier.fillMaxWidth().heightIn(min = 54.dp).padding(start = 16.dp, end = 6.dp), Arrangement.spacedBy(10.dp), Alignment.CenterVertically) {
                when {
                    failed != null -> Glyph(R.drawable.ic_circle_x, null, 18.dp, goatty.danger.c)
                    saving == Saving.Now -> Spinner(16.dp)
                    else -> Glyph(R.drawable.ic_circle_check, null, 18.dp, goatty.success.c)
                }
                Text(
                    failed?.why ?: if (saving == Saving.Now) "Saving" else "New shells use it", Modifier.weight(1f).padding(vertical = 8.dp),
                    style = MaterialTheme.typography.bodyMedium, maxLines = 3, overflow = TextOverflow.Ellipsis,
                )
                if (undo) TextButton(onUndo) { Text("Undo") }
                if (failed != null) TextButton(onRetry) { Text("Try again") }
                if (saving == Saving.Done) TextButton(onReload) { Text("Use in open shells", maxLines = 1) }
            }
        }
    }
}
