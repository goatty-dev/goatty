package dev.goatty.mobile.ui.hosts

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.Settings
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.BuildConfig
import dev.goatty.mobile.R
import dev.goatty.mobile.core.AgentCard
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.ProgramState
import dev.goatty.mobile.core.RunningCard
import dev.goatty.mobile.core.StartView
import dev.goatty.mobile.core.Target
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.core.Way
import dev.goatty.mobile.core.WorkspaceCard
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Asking
import dev.goatty.mobile.ui.Brand
import dev.goatty.mobile.ui.Fact
import dev.goatty.mobile.ui.Finder
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.LocalWindow
import dev.goatty.mobile.ui.Logo
import dev.goatty.mobile.ui.Menu
import dev.goatty.mobile.ui.MenuItem
import dev.goatty.mobile.ui.Monogram
import dev.goatty.mobile.ui.Notice
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.ProgramTile
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.ReportLine
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.label
import dev.goatty.mobile.ui.tile

/** What the start screen leads to; empty in pictures. */
class HomeActions(
    val workspace: (WorkspaceCard) -> Unit = {},
    /** Right into the tab it was left at. */
    val lastTab: (WorkspaceCard) -> Unit = {},
    val pin: (WorkspaceCard) -> Unit = {},
    val rename: (WorkspaceCard) -> Unit = {},
    val close: (WorkspaceCard) -> Unit = {},
    val newWorkspace: () -> Unit = {},
    val agent: (AgentCard) -> Unit = {},
    val running: (RunningCard) -> Unit = {},
    val shell: (HostView) -> Unit = {},
    val host: (HostView) -> Unit = {},
    val add: () -> Unit = {},
    val scan: () -> Unit = {},
    val lookAround: (() -> Unit)? = null,
    val search: () -> Unit = {},
    val notices: () -> Unit = {},
)

/** The host that lives inside the app, to test without a computer. Only debug builds offer it. */
const val DEMO = "demo"

/** Signing in there needs no question, as far as the app knows. */
private val HostView.asksNothing get() = host.key != null || host.hasPassword || host.way == Way.TAILSCALE

/** Where the app starts: back into what's there, or into something new. */
@Composable
fun HomeScreen(state: AppState) {
    val core = state.core
    val hosts by core.hosts.collectAsStateWithLifecycle()
    val start by core.start.collectAsStateWithLifecycle()
    val settings by core.settings.collectAsStateWithLifecycle()
    val notices by core.notices.collectAsStateWithLifecycle()
    val network by core.network.collectAsStateWithLifecycle()
    LaunchedEffect(Unit) { core.reread(Topic.WORKSPACES) }
    // Look what's going on where it costs little: a login that needs no question.
    LaunchedEffect(network, state.lock.locked) {
        val net = network?.takeIf { it.online } ?: return@LaunchedEffect
        val since = System.currentTimeMillis() / 1000 - QUIET_DAYS * 86_400
        val all = core.hosts.value
        all.computers().filter { it.phase == Phase.Idle && all.ways(it.host.id).any { w -> w.asksNothing } && all.lastUsed(it).toLong() > since && it.host.id !in state.left }
            .sortedByDescending(all::lastUsed).take(if (net.cellular || net.metered) 1 else QUIET_HOSTS).forEach { core.app.connectQuietly(it.host.id) }
    }
    HomePage(
        hosts, start, settings.pinned, notices.size,
        HomeActions(
            workspace = { state.look(it.uid) },
            lastTab = { state.open(Target.Workspace(it.uid, null)) },
            pin = { w -> state.run({ core.change { it.copy(pinned = if (it.pinned == w.uid) null else w.uid) } }) },
            rename = { state.asking = Asking.Rename(it.uid, it.name) },
            close = { state.asking = Asking.Close(it.uid, it.name) },
            newWorkspace = { state.asking = Asking.NewWorkspace(null) },
            agent = { state.open(Target.Session(it.hostId, it.session)) },
            running = { state.open(Target.Session(it.hostId, it.session)) },
            shell = { state.open(Target.Shell(it.host.id, null)) },
            host = { state.go(Screen.Host(it.host.id)) },
            add = { state.go(Screen.AddHost) },
            scan = { state.go(Screen.Scan) },
            lookAround = if (BuildConfig.DEBUG) state::lookAround else null,
            search = { state.finder = Finder.EVERYTHING },
            notices = { state.go(Screen.Notices) },
        ),
    ) { Hints(state) }
}

/** Contacted without being asked: only those used lately, and only a few. */
private const val QUIET_HOSTS = 4
private const val QUIET_DAYS = 7

/** Things to know once, when they matter. */
@Composable
private fun Hints(state: AppState) {
    val context = LocalContext.current
    val prefs = state.core.prefs
    var killed by remember { mutableStateOf(prefs.getBoolean(KILLED, false)) }
    if (killed) Notice(goatty.accentTone, "This phone stopped goatty", "Allow it to run in the background and it stays connected.", R.drawable.ic_zap) {
        PrimaryButton("Battery settings", R.drawable.ic_sliders) {
            killed = false
            prefs.edit().remove(KILLED).apply()
            context.openBatterySettings()
        }
        QuietButton("Leave it", R.drawable.ic_x) {
            killed = false
            prefs.edit().remove(KILLED).putBoolean(KILLED_OVER, true).apply()
        }
    }
}

/** The phone's battery saving ended the app while it was connected. */
const val KILLED = "killed"
const val KILLED_OVER = "killed_over"

/** Where the phone says how much an app may do in the background. */
private fun Context.openBatterySettings() {
    startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null)))
}

/** New ones go to the end, so nothing moves under a finger. */
@Composable
private fun <T> steady(all: List<T>, key: (T) -> String): List<T> {
    val order = remember { mutableListOf<String>() }
    val keys = all.map(key)
    order.retainAll(keys.toSet())
    order += keys - order.toSet()
    return all.sortedBy { order.indexOf(key(it)) }
}

@Composable
fun HomePage(hosts: List<HostView>, start: StartView, pinned: String? = null, notices: Int = 0, act: HomeActions = HomeActions(), hints: @Composable () -> Unit = {}) {
    Page("goatty", big = true, brand = { Brand() }, actions = {
        if (hosts.isNotEmpty()) {
            if (notices > 0) IconAction(R.drawable.ic_bell, "Recent notifications", onClick = act.notices)
            IconAction(R.drawable.ic_search, "Search everything", onClick = act.search)
        }
    }) {
        if (hosts.isEmpty()) {
            Welcome(act.scan, act.add, act.lookAround)
            return@Page
        }
        hints()
        if (hosts.all { it.host.id == DEMO }) {
            Notice(goatty.accentTone, "Now with your own", "Any computer you reach over SSH.", R.drawable.ic_server) { PrimaryButton("Add a host", R.drawable.ic_plus, onClick = act.add) }
        }
        val on = { id: String -> hosts.of(id) }
        val (waiting, busy) = steady(start.agents) { "${it.hostId} ${it.session}" }.partition { it.report?.state == ProgramState.BLOCKED }
        for ((title, agents) in listOf("Needs you" to waiting, "Agents" to busy)) {
            if (agents.isEmpty()) continue
            SectionTitle(title)
            Group {
                for (a in agents) Item(
                    a.label(),
                    leading = { ProgramTile(a.icon) }, onClick = { act.agent(a) },
                    below = {
                        Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
                            ReportLine(a.report)
                            Place(on(a.hostId), hosts, a.cwd)
                        }
                    },
                )
            }
        }
        if (start.workspaces.isNotEmpty()) {
            SectionTitle("Workspaces") {
                IconAction(R.drawable.ic_plus, "New workspace", goatty.accentText.c, onClick = act.newWorkspace)
            }
            Group { for (w in steady(start.workspaces) { it.uid }) WorkspaceRow(w, hosts, w.uid == pinned, act) }
        }
        val running = steady(start.running) { "${it.hostId} ${it.session}" }
        if (running.isNotEmpty()) {
            SectionTitle("Still running")
            Group {
                for (r in running) Item(
                    r.label(), leading = { ProgramTile(r.icon) }, below = { Place(on(r.hostId), hosts, r.cwd, r.created) }, onClick = { act.running(r) },
                )
            }
        }
        SectionTitle("New shell")
        Group {
            for (h in steady(hosts.computers().sortedByDescending(hosts::lastUsed)) { it.host.id }) {
                Item(
                    hosts.nameOf(h.host), h.words().takeIf { h.phase != Phase.Connected }, leading = { HostTile(h) }, onClick = { act.shell(h) }, onLongClick = { act.host(h) },
                    trailing = { if (h.busy) Spinner() else Glyph(if (h.phase == Phase.Connected) R.drawable.ic_plus else R.drawable.ic_plug, null, 20.dp) },
                )
            }
        }
    }
}

/** A workspace: its sign and its name first, then what's in it. */
@Composable
private fun WorkspaceRow(w: WorkspaceCard, hosts: List<HostView>, pinned: Boolean, act: HomeActions) {
    var menu by remember { mutableStateOf(false) }
    Row(
        Modifier.fillMaxWidth().tile().combinedClickable(onLongClickLabel = "More", onLongClick = { menu = true }) { act.workspace(w) }
            .heightIn(min = 76.dp).padding(start = 14.dp, end = 4.dp, top = 12.dp, bottom = 12.dp),
        Arrangement.spacedBy(14.dp), Alignment.CenterVertically,
    ) {
        Monogram(w.uid, w.name, 48.dp)
        Column(Modifier.weight(1f), Arrangement.spacedBy(4.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(w.name, Modifier.weight(1f, fill = false), goatty.text.c, style = MaterialTheme.typography.titleLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (pinned) Glyph(R.drawable.ic_bookmark, "Opens at the start", 15.dp, goatty.accentText.c)
            }
            val on = w.hosts.mapNotNull { h -> hosts.of(h.hostId) }
            Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
                // Two names fit next to each other on a phone, the rest is a number.
                for (h in on.take(2)) Fact(R.drawable.ic_server, hosts.nameOf(h.host), tint = h.color.c)
                if (on.size > 2) Told("+${on.size - 2}")
            }
            val tabs = if (w.tabs == 1u) "1 tab" else "${w.tabs} tabs"
            Text(if (w.lastUsed > 0uL) "$tabs, ${ago(w.lastUsed)}" else tabs, color = goatty.faint.c, style = MaterialTheme.typography.bodySmall, maxLines = 1)
        }
        Box {
            IconAction(R.drawable.ic_ellipsis, "Options for ${w.name}") { menu = true }
            Menu(menu, { menu = false }) {
                fun then(does: (WorkspaceCard) -> Unit) = {
                    menu = false
                    does(w)
                }
                MenuItem("Go to its last tab", R.drawable.ic_square_terminal, onClick = then(act.lastTab))
                MenuItem(if (pinned) "Don't open at the start" else "Open at the start", R.drawable.ic_bookmark, onClick = then(act.pin))
                MenuItem("Rename", R.drawable.ic_tag, onClick = then(act.rename))
                MenuItem("Close", R.drawable.ic_x, danger = true, onClick = then(act.close))
            }
        }
    }
}

@Composable
private fun Told(text: String) = Text(text, color = goatty.muted.c, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)

@Composable
fun Welcome(onScan: () -> Unit, onAdd: () -> Unit, onLookAround: (() -> Unit)? = null) {
    // On its side a phone has no height to spare, and the buttons are what matters.
    val low = LocalWindow.current.low
    Column(Modifier.fillMaxWidth().padding(vertical = if (low) 12.dp else 48.dp, horizontal = 12.dp), Arrangement.spacedBy(12.dp), Alignment.CenterHorizontally) {
        if (!low) {
            Logo(112.dp)
            Spacer(Modifier.height(4.dp))
        }
        Text("Your terminals, still running", style = MaterialTheme.typography.headlineMedium, color = goatty.text.c, textAlign = TextAlign.Center)
        Text(
            "In goatty on your computer, open the settings, go to Network and choose Pair a phone. Then scan the code.",
            style = MaterialTheme.typography.bodyLarge, color = goatty.muted.c, textAlign = TextAlign.Center,
        )
        Spacer(Modifier.height(12.dp))
        if (low) Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            PrimaryButton("Scan a code", R.drawable.ic_scan_qr_code, Modifier.weight(1f), onClick = onScan)
            QuietButton("Add a host", R.drawable.ic_plus, Modifier.weight(1f), onClick = onAdd)
            if (onLookAround != null) QuietButton("Look around first", R.drawable.ic_play, Modifier.weight(1f), onClick = onLookAround)
        } else {
            PrimaryButton("Scan a code", R.drawable.ic_scan_qr_code, Modifier.fillMaxWidth(), onClick = onScan)
            QuietButton("Add a host", R.drawable.ic_plus, Modifier.fillMaxWidth(), onClick = onAdd)
            if (onLookAround != null) QuietButton("Look around first", R.drawable.ic_play, Modifier.fillMaxWidth(), onClick = onLookAround)
        }
    }
}
