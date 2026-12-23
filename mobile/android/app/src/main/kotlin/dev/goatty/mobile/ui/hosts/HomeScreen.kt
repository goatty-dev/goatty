package dev.goatty.mobile.ui.hosts

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.GoattyApplication
import dev.goatty.mobile.R
import dev.goatty.mobile.core.AgentCard
import dev.goatty.mobile.core.Area
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.ProgramState
import dev.goatty.mobile.core.RunningCard
import dev.goatty.mobile.core.StartView
import dev.goatty.mobile.core.Target
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.core.WorkspaceCard
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Asking
import dev.goatty.mobile.ui.Brand
import dev.goatty.mobile.ui.Dot
import dev.goatty.mobile.ui.Fact
import dev.goatty.mobile.ui.Facts
import dev.goatty.mobile.ui.Finder
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.IconTile
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.LocalWindow
import dev.goatty.mobile.ui.Logo
import dev.goatty.mobile.ui.Notice
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.ProgramTile
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.ReportPill
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty

/** What the start screen leads to; empty in pictures. */
class HomeActions(
    val workspace: (WorkspaceCard) -> Unit = {},
    val pin: (WorkspaceCard) -> Unit = {},
    val rename: (WorkspaceCard) -> Unit = {},
    val close: (WorkspaceCard) -> Unit = {},
    val newWorkspace: () -> Unit = {},
    val agent: (AgentCard) -> Unit = {},
    val running: (RunningCard) -> Unit = {},
    val shell: (HostView) -> Unit = {},
    val host: (HostView) -> Unit = {},
    val add: () -> Unit = {},
    val lookAround: () -> Unit = {},
    val search: () -> Unit = {},
    val notices: () -> Unit = {},
)

/** The host that lives inside the app. */
const val DEMO = "demo"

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
        core.hosts.value.filter { it.phase == Phase.Idle && (it.host.key != null || it.host.hasPassword) && it.host.lastUsed.toLong() > since && it.host.id !in state.left }
            .sortedByDescending { it.host.lastUsed }.take(if (net.cellular || net.metered) 1 else QUIET_HOSTS).forEach { core.app.connect(it.host.id) }
    }
    HomePage(
        hosts, start, settings.pinned, notices.size,
        HomeActions(
            workspace = { state.open(Target.Workspace(it.uid, null)) },
            pin = { w -> state.run({ core.change { it.copy(pinned = if (it.pinned == w.uid) null else w.uid) } }) },
            rename = { state.asking = Asking.Rename(it.uid, it.name) },
            close = { state.asking = Asking.Close(it.uid, it.name) },
            newWorkspace = { state.asking = Asking.NewWorkspace(null) },
            agent = { state.open(Target.Session(it.hostId, it.session)) },
            running = { state.open(Target.Session(it.hostId, it.session)) },
            shell = { state.open(Target.Shell(it.host.id, null)) },
            host = { state.go(Screen.Host(it.host.id)) },
            add = { state.go(Screen.EditHost(null)) },
            lookAround = state::lookAround,
            search = { state.finder = Finder.EVERYTHING },
            notices = { state.go(Screen.Notices) },
        ),
    ) { Hints(state, hosts) }
}

/** Contacted without being asked: only those used lately, and only a few. */
private const val QUIET_HOSTS = 4
private const val QUIET_DAYS = 7

/** Things to know once, when they matter. */
@Composable
private fun Hints(state: AppState, hosts: List<HostView>) {
    val context = LocalContext.current
    val prefs = state.core.prefs
    var over by remember { mutableStateOf(prefs.getBoolean(ASKED, false)) }
    var killed by remember { mutableStateOf(prefs.getBoolean(KILLED, false)) }
    fun done() {
        prefs.edit().putBoolean(ASKED, true).apply()
        over = true
    }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) (context.applicationContext as? GoattyApplication)?.background?.allowed()
        done()
    }
    val quiet = Build.VERSION.SDK_INT >= 33 && context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
    when {
        quiet && !over && hosts.any { it.phase == Phase.Connected && it.host.id != DEMO } -> Notice(goatty.accentTone, "Hear when an agent needs you", "Also shows that goatty stays connected.", R.drawable.ic_bell) {
            PrimaryButton("Allow", R.drawable.ic_bell) { ask.launch(Manifest.permission.POST_NOTIFICATIONS) }
            QuietButton("Not now", R.drawable.ic_x, onClick = ::done)
        }
        killed -> Notice(goatty.accentTone, "This phone stopped goatty", "Allow it to run in the background and it stays connected.", R.drawable.ic_zap) {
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
}

private const val ASKED = "asked_for_notifications"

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
            Welcome(act.add, act.lookAround)
            return@Page
        }
        hints()
        if (hosts.all { it.host.id == DEMO }) {
            Notice(goatty.accentTone, "Now with your own", "Any computer you reach over SSH.", R.drawable.ic_server) { PrimaryButton("Add a host", R.drawable.ic_plus, onClick = act.add) }
        }
        val named = { id: String -> hosts.find { it.host.id == id }?.let { hosts.nameOf(it.host) } }
        val (waiting, busy) = steady(start.agents) { "${it.hostId} ${it.session}" }.partition { it.report?.state == ProgramState.BLOCKED }
        for ((title, agents) in listOf("Needs you" to waiting, "Agents" to busy)) {
            if (agents.isEmpty()) continue
            SectionTitle(title)
            Group {
                for (a in agents) Item(
                    a.report?.message?.ifBlank { null } ?: a.report?.title?.ifBlank { null } ?: a.title.ifBlank { a.name },
                    leading = { ProgramTile(a.icon) }, below = { Place(named(a.hostId), a.cwd) }, onClick = { act.agent(a) }, trailing = { ReportPill(a.report) },
                )
            }
        }
        if (start.workspaces.isNotEmpty()) {
            SectionTitle("Workspaces") {
                IconAction(R.drawable.ic_plus, "New workspace", goatty.accentText.c, onClick = act.newWorkspace)
            }
            BoxWithConstraints {
                val columns = if (maxWidth >= 560.dp) 3 else 2
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    for (row in steady(start.workspaces) { it.uid }.chunked(columns)) {
                        Row(Modifier.height(IntrinsicSize.Min), Arrangement.spacedBy(8.dp)) {
                            for (w in row) Card(w, hosts, w.uid == pinned, act, Modifier.weight(1f).fillMaxHeight())
                            repeat(columns - row.size) { Spacer(Modifier.weight(1f)) }
                        }
                    }
                }
            }
        }
        val running = steady(start.running) { "${it.hostId} ${it.session}" }
        if (running.isNotEmpty()) {
            SectionTitle("Still running")
            Group {
                for (r in running) Item(
                    r.name ?: r.title.ifBlank { r.process ?: "Shell" }, leading = { ProgramTile(r.icon) }, below = { Place(named(r.hostId), r.cwd) }, onClick = { act.running(r) },
                )
            }
        }
        SectionTitle("New shell")
        Group {
            for (h in steady(hosts.sortedByDescending { it.host.lastUsed }) { it.host.id }) {
                Item(
                    hosts.nameOf(h.host), h.words().takeIf { h.phase != Phase.Connected }, leading = { IconTile(h.icon(), badge = h.color()) }, onClick = { act.shell(h) }, onLongClick = { act.host(h) },
                    trailing = { if (h.busy) Spinner() else Glyph(if (h.phase == Phase.Connected) R.drawable.ic_plus else R.drawable.ic_plug, null, 20.dp) },
                )
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun Card(w: WorkspaceCard, hosts: List<HostView>, pinned: Boolean, act: HomeActions, modifier: Modifier) {
    var menu by remember { mutableStateOf(false) }
    Box(modifier) {
        Column(
            Modifier.fillMaxWidth().fillMaxHeight().clip(MaterialTheme.shapes.large).background(goatty.card.c)
                .combinedClickable(onLongClickLabel = "More", onLongClick = { menu = true }) { act.workspace(w) }.padding(12.dp),
            Arrangement.spacedBy(8.dp),
        ) {
            Miniature(w.preview)
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(w.name, Modifier.weight(1f), goatty.text.c, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (pinned) Glyph(R.drawable.ic_bookmark_plus, "Opens at the start", 15.dp, goatty.accentText.c)
            }
            Facts {
                Fact(R.drawable.ic_square_terminal, if (w.tabs == 1u) "1 tab" else "${w.tabs} tabs")
                // What's known of hosts that aren't connected is as old as this.
                val stale = w.hosts.none { h -> hosts.any { it.host.id == h.hostId && it.phase == Phase.Connected } }
                val at = w.hosts.maxOfOrNull { it.at } ?: 0uL
                if (stale && at > 0uL) Fact(R.drawable.ic_history, ago(at).removeSuffix(" ago").removePrefix("Just ").replaceFirstChar(Char::uppercase))
            }
            for (h in w.hosts.take(3)) {
                val host = hosts.find { it.host.id == h.hostId } ?: continue
                Row(horizontalArrangement = Arrangement.spacedBy(7.dp), verticalAlignment = Alignment.CenterVertically) {
                    Dot(host.color(), 7.dp)
                    Text(hosts.nameOf(host.host), color = goatty.muted.c, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
        DropdownMenu(menu, { menu = false }, containerColor = goatty.menu.c) {
            @Composable
            fun Choice(text: String, icon: Int, red: Boolean = false, does: (WorkspaceCard) -> Unit) = DropdownMenuItem(
                { Text(text, color = if (red) goatty.dangerTone.text.c else goatty.text.c) },
                {
                    menu = false
                    does(w)
                },
                leadingIcon = { Glyph(icon, null, 18.dp, if (red) goatty.dangerTone.text.c else goatty.muted.c) },
            )
            Choice(if (pinned) "Don't open at the start" else "Open here next time", R.drawable.ic_bookmark_plus, does = act.pin)
            Choice("Rename", R.drawable.ic_tag, does = act.rename)
            Choice("Close", R.drawable.ic_x, true, act.close)
        }
    }
}

/** How the panes of the tab in front lie. */
@Composable
private fun Miniature(preview: List<Area>) {
    val (back, pane, line) = Triple(goatty.inset.c, goatty.control.c, goatty.faint.c)
    Spacer(Modifier.fillMaxWidth().height(58.dp).clip(MaterialTheme.shapes.small).drawBehind {
        drawRect(back)
        val edge = 3.dp.toPx()
        val (w, h) = size.width - 2 * edge to size.height - 2 * edge
        for (a in preview.ifEmpty { listOf(Area(0f, 0f, 1f, 1f)) }) {
            val gap = 1.5.dp.toPx()
            val at = Offset(edge + a.x * w + gap, edge + a.y * h + gap)
            val room = Size((a.width * w - 2 * gap).coerceAtLeast(1f), (a.height * h - 2 * gap).coerceAtLeast(1f))
            drawRoundRect(pane, at, room, CornerRadius(4.dp.toPx()))
            // Two lines of text, so it reads as a terminal.
            for ((i, part) in listOf(0.7f, 0.45f).withIndex()) {
                val y = at.y + 7.dp.toPx() + i * 6.dp.toPx()
                if (y < at.y + room.height - 4.dp.toPx()) drawRect(line, Offset(at.x + 6.dp.toPx(), y), Size((room.width - 12.dp.toPx()).coerceAtLeast(0f) * part, 2.dp.toPx()))
            }
        }
    })
}

/** How long ago, for something that happened at [at] (Unix time). */
fun ago(at: ULong, now: Long = System.currentTimeMillis() / 1000): String {
    val s = (now - at.toLong()).coerceAtLeast(0)
    return when {
        s < 90 -> "Just now"
        s < 90 * 60 -> "${(s + 30) / 60} min ago"
        s < 36 * 3600 -> "${(s + 1800) / 3600} h ago"
        else -> "${(s + 43_200) / 86_400} days ago"
    }
}

/** The host and the folder something runs in. */
@Composable
private fun Place(host: String?, folder: String?) = Facts {
    if (!host.isNullOrEmpty()) Fact(R.drawable.ic_server, host)
    if (!folder.isNullOrEmpty()) Fact(R.drawable.ic_folder_open, shortPath(folder))
}

@Composable
fun Welcome(onAdd: () -> Unit, onLookAround: () -> Unit = {}) {
    // On its side a phone has no height to spare, and the buttons are what matters.
    val low = LocalWindow.current.low
    Column(Modifier.fillMaxWidth().padding(vertical = if (low) 12.dp else 48.dp, horizontal = 12.dp), Arrangement.spacedBy(12.dp), Alignment.CenterHorizontally) {
        if (!low) {
            Logo(112.dp)
            Spacer(Modifier.height(4.dp))
        }
        Text("Your terminals, still running", style = MaterialTheme.typography.headlineMedium, color = goatty.text.c, textAlign = TextAlign.Center)
        Text(
            "Connect to a computer over SSH. What you start there keeps going when you leave.",
            style = MaterialTheme.typography.bodyLarge, color = goatty.muted.c, textAlign = TextAlign.Center,
        )
        Spacer(Modifier.height(12.dp))
        if (low) Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            PrimaryButton("Add a host", R.drawable.ic_plus, Modifier.weight(1f), onClick = onAdd)
            QuietButton("Look around first", R.drawable.ic_play, Modifier.weight(1f), onClick = onLookAround)
        } else {
            PrimaryButton("Add a host", R.drawable.ic_plus, Modifier.fillMaxWidth(), onClick = onAdd)
            QuietButton("Look around first", R.drawable.ic_play, Modifier.fillMaxWidth(), onClick = onLookAround)
        }
    }
}
