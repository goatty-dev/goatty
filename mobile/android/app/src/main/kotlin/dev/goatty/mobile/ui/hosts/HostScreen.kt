package dev.goatty.mobile.ui.hosts

import android.text.format.DateFormat
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.ChangedKey
import dev.goatty.mobile.core.DaemonProblem
import dev.goatty.mobile.core.DataUse
import dev.goatty.mobile.core.FailureKind
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.LoginWay
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.SessionView
import dev.goatty.mobile.core.Target
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.core.Way
import dev.goatty.mobile.core.openTailscale
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.ChoiceRow
import dev.goatty.mobile.ui.Code
import dev.goatty.mobile.ui.Dot
import dev.goatty.mobile.ui.Empty
import dev.goatty.mobile.ui.Fact
import dev.goatty.mobile.ui.Facts
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.IconTile
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Leads
import dev.goatty.mobile.ui.Menu
import dev.goatty.mobile.ui.MenuItem
import dev.goatty.mobile.ui.Mono
import dev.goatty.mobile.ui.Notice
import dev.goatty.mobile.ui.Option
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.Pill
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.SheetTitle
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.setup.ToolsNotice
import dev.goatty.mobile.ui.setup.unfitted
import dev.goatty.mobile.ui.terminal.Bottom
import dev.goatty.mobile.ui.tile
import dev.goatty.mobile.ui.ways.TailscaleOff
import dev.goatty.mobile.ui.words
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** What the page can do; empty in previews and screenshots. */
class HostActions(
    val connect: () -> Unit = {},
    val disconnect: () -> Unit = {},
    val install: (endSessions: Boolean) -> Unit = {},
    val forgetHostKey: () -> Unit = {},
    val setUpKey: () -> Unit = {},
    val open: (SessionView) -> Unit = {},
    val shell: () -> Unit = {},
    val end: (SessionView) -> Unit = {},
    /** One of its connections. */
    val edit: (String) -> Unit = {},
    /** Which connection to try first; null: the app chooses. */
    val first: (String?) -> Unit = {},
    val remove: () -> Unit = {},
    val color: (UByte?) -> Unit = {},
    /** Up (-1) or down (1) in the list. */
    val move: (Int) -> Unit = {},
    val resetData: () -> Unit = {},
    val back: () -> Unit = {},
    val openTailscale: () -> Unit = {},
    /** Who may open it without SSH. */
    val tailscale: () -> Unit = {},
    val pairAgain: () -> Unit = {},
    /** Use it through goattyd, or without. */
    val way: (Way) -> Unit = {},
    /** Let `tmux` keep the terminals. */
    val useTmux: () -> Unit = {},
)

@Composable
fun HostScreen(state: AppState, opened: String) {
    val hosts by state.core.hosts.collectAsStateWithLifecycle()
    // The connection in use: it may be another one than when this page was opened.
    val view = hosts.of(opened)
    if (view == null) {
        LaunchedEffect(Unit) { state.back() }
        return
    }
    val id = view.host.id
    val ways = hosts.ways(id)
    var keyBusy by remember { mutableStateOf(false) }
    val opening by state.core.opening.collectAsStateWithLifecycle()
    var counted by remember { mutableIntStateOf(0) }
    val data by produceState<DataUse?>(null, id, counted, view.host.way) {
        while (true) {
            // What a paired host sends isn't counted.
            value = if (view.host.way == Way.TAILSCALE) null else withContext(Dispatchers.IO) { state.core.app.dataUse(id) }
            delay(2_000)
        }
    }
    // A download's progress comes without a word.
    if (view.phase is Phase.Installing) {
        LaunchedEffect(Unit) {
            while (true) {
                delay(250)
                state.core.changed(Topic.HOSTS)
            }
        }
    }
    val app = state.core.app
    val context = LocalContext.current
    val setups by state.core.setups.collectAsStateWithLifecycle()
    // Whether goatty's shell is complete there.
    val fits = view.phase == Phase.Connected && view.host.way != Way.SHELL && id != DEMO
    LaunchedEffect(fits) { if (fits) state.edit(failed = {}) { app.loadSetup(id) } }
    var later by remember { mutableStateOf(state.core.prefs.getStringSet(LATER, emptySet()).orEmpty()) }
    HostPage(
        view, keyBusy,
        HostActions(
            connect = {
                state.left -= ways.map { it.host.id }.toSet()
                app.connect(id)
            },
            disconnect = {
                state.left += ways.map { it.host.id }
                state.run({ app.disconnect(id) })
            },
            install = { app.installDaemon(id, it) },
            forgetHostKey = { state.run({ app.forgetHostKey(id) }, { app.connect(id) }) },
            setUpKey = {
                keyBusy = true
                state.run(
                    { app.setUpKey(id, view.host.key).also { state.core.reread(Topic.KEYS) } },
                    done = {
                        keyBusy = false
                        state.say("${it.name} signs in to ${hosts.nameOf(view.host)} from now on.")
                    },
                    failed = {
                        keyBusy = false
                        state.say(it.words())
                    },
                )
            },
            open = { state.open(Target.Session(id, it.id)) },
            shell = { state.open(Target.Shell(id, null)) },
            end = { s -> state.run({ app.endSession(id, s.id); state.core.reread(Topic.PANES) }) },
            edit = { state.go(Screen.EditHost(it)) },
            first = { way ->
                state.run({
                    app.preferWay(id, way)
                    state.core.reread(Topic.HOSTS)
                })
            },
            // Nothing is lost with it, so nothing is asked.
            remove = {
                state.run({
                    app.forgetHost(id)
                    state.core.reread(Topic.HOSTS)
                })
            },
            color = { c ->
                state.run({
                    app.setHostColor(id, c)
                    state.core.reread(Topic.HOSTS)
                })
            },
            move = { by ->
                state.run({
                    app.moveHost(id, by)
                    state.core.reread(Topic.HOSTS)
                })
            },
            resetData = {
                state.run({ app.resetDataUse(id) }, { counted++ })
            },
            back = { state.back() },
            openTailscale = context::openTailscale,
            tailscale = { state.go(Screen.HostTailscale(id)) },
            pairAgain = { state.go(Screen.Scan) },
            way = { way -> state.run({ app.setWay(id, way); state.core.reread(Topic.HOSTS) }) },
            useTmux = {
                state.run({
                    app.saveHost(view.host.copy(onConnect = TMUX), null)
                    state.core.reread(Topic.HOSTS)
                })
            },
        ),
        opening = opening != null, title = hosts.nameOf(view.host), data = data, at = hosts.computers().indexOf(view), count = hosts.computers().size, through = hosts.through(view.host),
        ways = ways.map { it to hosts.wayName(it) },
        tools = {
            val setup = setups[id]
            if (fits && setup != null && ways.none { it.host.id in later }) {
                val offers = setup.plugins.any { it.unfitted && it.enabled }
                LaunchedEffect(offers) { if (offers) state.run({ app.toolsOffered(id) }, failed = {}) }
                ToolsNotice(state, setup) {
                    later = later + id
                    state.core.prefs.edit().putStringSet(LATER, later).apply()
                }
            }
        },
    )
}

/** Hosts whose shell stays as it is. */
private const val LATER = "tools-later"

@Composable
fun HostPage(
    view: HostView, keyBusy: Boolean, act: HostActions, opening: Boolean = false, title: String = view.host.label, startWithDetails: Boolean = false,
    data: DataUse? = null, at: Int = 0, count: Int = 1, through: String? = null,
    /** All that lead to the host, with what they are called. */
    ways: List<Pair<HostView, String>> = emptyList(), tools: @Composable () -> Unit = {},
) {
    var ask by remember { mutableStateOf<Any?>(null) }
    val phase = view.phase
    // It runs in the app itself: there's nothing to sign in to.
    val demo = view.host.id == DEMO
    Page(
        title, onBack = act.back,
        actions = {
            if (demo) IconAction(R.drawable.ic_trash, "Remove the demo", onClick = act.remove) else IconAction(R.drawable.ic_pencil, "Edit") { act.edit(view.host.id) }
            HostMenu(view, act)
        },
        bottom = when (phase) {
            Phase.Connected -> { { PrimaryButton("New shell", R.drawable.ic_plus, Modifier.fillMaxWidth(), busy = opening, onClick = act.shell) } }
            Phase.Idle -> { { PrimaryButton("Connect", R.drawable.ic_plug, Modifier.fillMaxWidth(), onClick = act.connect) } }
            Phase.Connecting -> { { QuietButton("Cancel", R.drawable.ic_x, Modifier.fillMaxWidth(), onClick = act.disconnect) } }
            else -> null
        },
    ) {
        Head(view, through)
        when (phase) {
            is Phase.Failed -> Failure(view, phase, act) { ask = "host key" }
            is Phase.NeedsUser -> Notice(goatty.warningTone, "Sign in again", phase.why.ifBlank { "The connection dropped." }, R.drawable.ic_lock) {
                PrimaryButton("Sign in", R.drawable.ic_lock, onClick = act.connect)
            }
            is Phase.Reconnecting -> if (view.tailscaleOff) TailscaleOff(view.host.onLan, act.openTailscale) else if (phase.why.isNotEmpty()) Body(phase.why, goatty.muted.c)
            is Phase.NeedsDaemon -> Daemon(view, phase, act) { ask = "end sessions" }
            is Phase.Installing -> Group {
                Item(phase.step.words(), if (phase.total > 0u) "${size(phase.done)} of ${size(phase.total)}" else null)
                if (phase.total > 0u) LinearProgressIndicator({ (phase.done.toFloat() / phase.total.toFloat()).coerceIn(0f, 1f) }, Modifier.fillMaxWidth())
                else LinearProgressIndicator(Modifier.fillMaxWidth())
            }
            else -> {}
        }
        if (phase == Phase.Connected) {
            if (view.updateAvailable) {
                Notice(goatty.accentTone, "Update for goattyd", "Your sessions keep running.", R.drawable.ic_download) {
                    QuietButton("Update", R.drawable.ic_download) { act.install(false) }
                }
            }
            if (view.host.way == Way.SHELL) Plain(view, act)
            // Only what this login showed: a saved key may not be welcome there anymore.
            when {
                demo || view.login == LoginWay.NOTHING || view.host.way == Way.TAILSCALE -> {}
                view.host.key == null -> Notice(goatty.accentTone, "Sign in without a password", "Makes a key on this phone and adds it to the host.", R.drawable.ic_shield_check) {
                    QuietButton("Set up a key", R.drawable.ic_key_round, busy = keyBusy, onClick = act.setUpKey)
                }
                view.login == LoginWay.PASSWORD -> Notice(goatty.warningTone, "The key was refused", "You were signed in with the password instead.", R.drawable.ic_key_round) {
                    QuietButton("Add the key to the host", R.drawable.ic_key_round, busy = keyBusy, onClick = act.setUpKey)
                }
            }
        }
        if (phase == Phase.Connected) tools()
        if (view.sessions.isNotEmpty()) {
            SectionTitle("Sessions")
            Group {
                for (s in view.sessions.sortedByDescending { it.id }) {
                    val here = s.pane != null
                    Item(
                        s.name(), detailLines = 1,
                        // Most have the same name and folder: how old one is tells it apart.
                        below = { Facts { s.cwd?.let { Fact(R.drawable.ic_folder_open, shortPath(it), path = true) }; if (s.created > 0u) Fact(R.drawable.ic_history, ago(s.created), whole = true) } },
                        leading = { IconTile(if (here) R.drawable.ic_square_terminal else R.drawable.ic_terminal, if (here) goatty.accentText.c else goatty.muted.c) },
                        onClick = if (phase == Phase.Connected || here) { { act.open(s) } } else null,
                        trailing = {
                            if (here) Pill("Open", goatty.accentTone) else if (s.attached > 0u) Pill("In use")
                            if (phase == Phase.Connected) SessionMenu(s, { act.open(s) }) { ask = s }
                        },
                    )
                }
            }
        } else if (phase == Phase.Connected && view.sessionsAt != null) {
            Empty(R.drawable.ic_square_terminal, "No sessions", if (view.host.way == Way.SHELL) "A shell you start ends with the connection." else "A shell you start keeps running when you leave.")
        }
        if (ways.size > 1) Connections(ways, act)
        Details(view, startWithDetails, data, at, count, through, act) { ask = "color" }
    }
    when (val a = ask) {
        is SessionView -> Ask("End ${a.name()}?", "End", { ask = null; act.end(a) }, { ask = null }, danger = true) {
            Body("Everything running in it stops, on all your devices.")
        }
        "color" -> Bottom({ ask = null }) { leave ->
            fun pick(c: UByte?) = leave {
                ask = null
                act.color(c)
            }
            SheetTitle("Color")
            Column(Modifier.padding(horizontal = 20.dp), Arrangement.spacedBy(14.dp)) {
                Body("Marks the host and its tabs everywhere in the app.", goatty.muted.c)
                for (row in listOf(1..6, 9..14)) {
                    Row(Modifier.fillMaxWidth(), Arrangement.SpaceBetween) {
                        for (c in row) {
                            val color = goatty.terminal[c].c
                            val on = goatty.terminal[c] == view.color
                            Box(
                                Modifier.size(48.dp).clip(CircleShape).selectable(on, role = Role.RadioButton) { pick(c.toUByte()) }.padding(6.dp).background(color, CircleShape), Alignment.Center,
                            ) { if (on) Glyph(R.drawable.ic_check, null, 18.dp, goatty.bg.c) }
                        }
                    }
                }
                QuietButton("Pick one for me", R.drawable.ic_palette, Modifier.fillMaxWidth()) { pick(null) }
            }
        }
        "host key" -> Ask("Trust the new key?", "Forget the old key", { ask = null; act.forgetHostKey() }, { ask = null }, danger = true) {
            Body("Only if you know why ${view.changedKey?.name ?: view.host.label} has a new key, for example after a reinstall. You see the new key before connecting.")
        }
        "end sessions" -> Ask("Update and end sessions?", "End and update", { ask = null; act.install(true) }, { ask = null }, danger = true) {
            Body("This goattyd is too old to hand its sessions over. Everything running in them stops.")
        }
    }
}

/** What else can be done with a session, in words: ending one is too much for an icon alone. */
@Composable
private fun SessionMenu(s: SessionView, onOpen: () -> Unit, onEnd: () -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        IconAction(R.drawable.ic_ellipsis, "Options for ${s.name()}") { open = true }
        Menu(open, { open = false }) {
            MenuItem("Open", R.drawable.ic_square_terminal) {
                open = false
                onOpen()
            }
            MenuItem("End session", R.drawable.ic_circle_x, danger = true) {
                open = false
                onEnd()
            }
        }
    }
}

/** What's also done with the host, in words. */
@Composable
private fun HostMenu(view: HostView, act: HostActions) {
    val on = view.phase == Phase.Connected || view.phase is Phase.Reconnecting || view.phase is Phase.NeedsUser
    val tailscale = view.hasTailscale && view.host.id != DEMO
    if (!on && !tailscale) return
    var open by remember { mutableStateOf(false) }
    Box {
        IconAction(R.drawable.ic_ellipsis, "More") { open = true }
        Menu(open, { open = false }) {
            if (tailscale) MenuItem("Pairing and devices", R.drawable.ic_link) {
                open = false
                act.tailscale()
            }
            if (on) MenuItem("Disconnect", R.drawable.ic_unlink) {
                open = false
                act.disconnect()
            }
        }
    }
}

/** Which host this is, and how it's doing. */
@Composable
private fun Head(view: HostView, through: String?) {
    val connected = view.phase == Phase.Connected
    Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 4.dp), Arrangement.spacedBy(16.dp), Alignment.CenterVertically) {
        HostTile(view, 56.dp, state = false)
        Column(Modifier.weight(1f), Arrangement.spacedBy(8.dp)) {
            Text(view.host.route, color = goatty.text.c, fontFamily = Mono, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (through != null) Body("Through $through", goatty.muted.c)
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                Pill(view.words(), dot = view.color())
                if (view.busy) Spinner(16.dp)
                if (connected) view.rttMs?.let { Pill("$it ms", icon = R.drawable.ic_zap) }
            }
        }
    }
}

/** The ways to a host that has more than one. When one fails, the app takes the next. */
@Composable
private fun Connections(ways: List<Pair<HostView, String>>, act: HostActions) {
    SectionTitle("Connections")
    Group {
        for ((way, name) in ways) Item(name, way.host.route, detailLines = 1, leading = { IconTile(if (way.host.way == Way.TAILSCALE) R.drawable.ic_link else R.drawable.ic_terminal) }, onClick = { act.edit(way.host.id) }) {
            when {
                way.phase == Phase.Connected -> Pill("In use", goatty.accentTone)
                way.phase is Phase.Failed -> Pill(way.words(), goatty.dangerTone)
                way.busy -> Spinner()
                else -> {}
            }
        }
        ChoiceRow(
            "Try first", listOf(Option(null, "Automatic", "Without SSH if you paired, else what's nearest")) + ways.map { (way, name) -> Option(way.host.id, name, way.host.route) },
            ways.find { it.first.picked }?.first?.host?.id, R.drawable.ic_list, act.first,
        )
    }
}

/** What's good to know once in a while. */
@Composable
private fun Details(view: HostView, startOpen: Boolean, data: DataUse?, at: Int, count: Int, through: String?, act: HostActions, onColor: () -> Unit) {
    var open by rememberSaveable { mutableStateOf(startOpen) }
    // It opens downwards, where there may be no room for it.
    val room = remember { BringIntoViewRequester() }
    val scope = rememberCoroutineScope()
    Group(Modifier.padding(top = 8.dp).bringIntoViewRequester(room)) {
        Item("Details", icon = R.drawable.ic_info, onClick = {
            open = !open
            if (open) scope.launch {
                withFrameNanos {}
                room.bringIntoView()
            }
        }, trailing = {
            Glyph(if (open) R.drawable.ic_chevron_up else R.drawable.ic_chevron_down, if (open) "Hide" else "Show", 18.dp, goatty.faint.c, Modifier.padding(end = 6.dp))
        })
        if (open) {
            val facts = listOf(
                "Connected" to when (view.host.way) {
                    Way.TAILSCALE -> view.host.pairedWay(view.near)
                    Way.SHELL -> "Over SSH, without goattyd"
                    Way.GOATTYD -> null
                },
                "Through" to through,
                "Reached at" to view.reachedAt,
                "Signed in with" to when (view.login) {
                    LoginWay.KEY -> "SSH key"
                    LoginWay.KEY_AND_MORE -> "SSH key and code"
                    LoginWay.PASSWORD -> "Password"
                    LoginWay.NOTHING -> "Nothing, none was asked for"
                    null -> null
                },
                "Hostname" to view.hostname.takeIf { view.host.way != Way.SHELL },
                "System" to view.os?.replaceFirstChar(Char::uppercase),
                "goattyd" to view.daemonVersion?.ifEmpty { null },
            )
            if (facts.any { it.second != null }) Column(Modifier.fillMaxWidth().tile().padding(16.dp), Arrangement.spacedBy(12.dp)) {
                for ((name, value) in facts) {
                    if (value == null) continue
                    Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                        Text(name, Modifier.width(116.dp), goatty.muted.c, style = MaterialTheme.typography.bodyMedium)
                        Text(value, Modifier.weight(1f), goatty.text.c, style = MaterialTheme.typography.bodyMedium)
                    }
                }
            }
            if (data != null) {
                val all = data.received + data.sent
                Item(
                    "${size(all)} of data", listOfNotNull(if (data.cellular > 0u) "${size(data.cellular)} of it over cellular" else null, if (data.since > 0u) "Counted since ${date(data.since)}" else null).joinToString("\n"),
                    R.drawable.ic_activity, trailing = { if (all > 0u) IconAction(R.drawable.ic_rotate_ccw, "Count from zero", onClick = act.resetData) },
                )
            }
            if (view.hasTailscale && view.host.id != DEMO) Item("Pairing and devices", "Who may open it without SSH", R.drawable.ic_link, onClick = act.tailscale, trailing = { Leads() })
            Item("Color", icon = R.drawable.ic_palette, onClick = onColor, trailing = { Box(Modifier.padding(end = 6.dp)) { Dot(view.color.c, 16.dp) } })
            if (count > 1) Item("Place in the list", "${at + 1} of $count", R.drawable.ic_list, trailing = {
                IconAction(R.drawable.ic_chevron_up, "Move up", goatty.text.c, at > 0) { act.move(-1) }
                IconAction(R.drawable.ic_chevron_down, "Move down", goatty.text.c, at < count - 1) { act.move(1) }
            })
        }
    }
}

@Composable
private fun Failure(view: HostView, phase: Phase.Failed, act: HostActions, onHostKey: () -> Unit) {
    when (phase.kind) {
        FailureKind.TAILSCALE -> TailscaleOff(view.host.onLan, act.openTailscale)
        FailureKind.NOT_PAIRED -> Notice(goatty.warningTone, "Not paired anymore", "The host doesn't know this phone. Someone unpaired it, or goatty was set up anew there.", R.drawable.ic_unlink) {
            PrimaryButton("Pair again", R.drawable.ic_scan_qr_code, onClick = act.pairAgain)
        }
        FailureKind.HOST_KEY_CHANGED -> if (view.host.way == Way.TAILSCALE) Notice(
            goatty.dangerTone, "This may not be ${view.host.label}", "It shows another key than when you paired. If goatty was set up anew there, pair again with a code from the computer itself.", R.drawable.ic_triangle_alert,
        ) {
            QuietButton("Leave", R.drawable.ic_arrow_left, onClick = act.back)
            QuietButton("Pair again", R.drawable.ic_scan_qr_code, danger = true, onClick = act.pairAgain)
        } else {
            val key = view.changedKey
            // A jump host's key is that host's matter, not the destination's.
            val other = key?.takeIf { it.hostId != view.host.id }?.name
            Notice(
                goatty.dangerTone, "This may not be ${other ?: view.host.label}",
                (if (other != null) "The way leads through it. " else "") + key.at() + " shows another key than last time. It was reinstalled, or someone is listening in. No password was sent to it.", R.drawable.ic_triangle_alert,
            ) {
                QuietButton("Leave", R.drawable.ic_arrow_left, onClick = act.back)
                QuietButton("It has a new key", R.drawable.ic_key_round, danger = true, onClick = onHostKey)
            }
            if (key != null) Code("New: ${key.fingerprint}" + key.saved?.let { "\nBefore: $it" }.orEmpty())
        }
        FailureKind.HOST_KEY_UNEXPECTED -> Notice(
            goatty.dangerTone, "This may not be ${view.changedKey?.name ?: view.host.label}",
            view.changedKey.at() + " shows another key than its code said. Maybe something else has its address in this network. No password was sent to it.", R.drawable.ic_triangle_alert,
        ) {
            PrimaryButton("Try again", R.drawable.ic_refresh, onClick = act.connect)
            QuietButton("Compare keys", R.drawable.ic_key_round, onClick = act.forgetHostKey)
        }
        FailureKind.DENIED -> Notice(goatty.dangerTone, "Sign-in refused", phase.why, R.drawable.ic_lock) { Again(act, view.host.id, true) }
        FailureKind.NETWORK -> Notice(goatty.dangerTone, "Can't reach ${view.host.address}", phase.why, R.drawable.ic_globe) { Again(act, view.host.id, true) }
        FailureKind.OTHER -> Notice(goatty.dangerTone, "That didn't work", phase.why, R.drawable.ic_circle_x) { Again(act, view.host.id, false) }
    }
}

/** Who shows the wrong key: of several addresses, the one that answered. */
private fun ChangedKey?.at() = this?.address?.takeIf { it.isNotEmpty() && it != name }?.let { "The computer at $it" } ?: "It"

/** Keeps terminals where goattyd isn't: joins the one that's there, or starts it. */
const val TMUX = "tmux new -A -s goatty"

/** What to expect of a host without goattyd, and what helps. */
@Composable
private fun Plain(view: HostView, act: HostActions) {
    val command = view.host.onConnect
    if (command == null) {
        Notice(goatty.accentTone, "Shells end with the connection", "Shells here live only as long as the connection. goattyd keeps them, and so does tmux if the host has it.", R.drawable.ic_unlink) {
            QuietButton("Use goattyd", R.drawable.ic_package) { act.way(Way.GOATTYD) }
            QuietButton("Use tmux", R.drawable.ic_terminal, onClick = act.useTmux)
        }
    } else {
        Group { Item("Runs on connect", command, R.drawable.ic_play, onClick = { act.edit(view.host.id) }, trailing = { Leads() }) }
    }
}

@Composable
private fun Again(act: HostActions, host: String, edit: Boolean) {
    PrimaryButton("Try again", R.drawable.ic_refresh, onClick = act.connect)
    if (edit) QuietButton("Edit", R.drawable.ic_pencil) { act.edit(host) }
}

@Composable
private fun Daemon(view: HostView, phase: Phase.NeedsDaemon, act: HostActions, onEnd: () -> Unit) {
    val available = phase.size
    when (val problem = phase.problem) {
        DaemonProblem.NotInstalled -> {
            Notice(goatty.accentTone, "Install goattyd", "The small program that keeps your terminals running on the host.", R.drawable.ic_package)
            if (available != null) {
                Group {
                    Item("Goes into ~/.local/share/goatty", icon = R.drawable.ic_folder_open)
                    Item("Needs no admin rights, opens no port", icon = R.drawable.ic_shield_check)
                    Item("${size(available)} for ${phase.system}", icon = R.drawable.ic_download)
                }
                PrimaryButton("Install", R.drawable.ic_download, Modifier.fillMaxWidth()) { act.install(false) }
                QuietButton("Use it without goattyd", R.drawable.ic_terminal, Modifier.fillMaxWidth()) { act.way(Way.SHELL) }
            } else {
                Body("There's no ready-made goattyd for ${phase.system.ifEmpty { "this system" }}. Install it there yourself and try again, or use plain shells.", goatty.muted.c)
                PrimaryButton("Use it without goattyd", R.drawable.ic_terminal, Modifier.fillMaxWidth()) { act.way(Way.SHELL) }
                QuietButton("Try again", R.drawable.ic_refresh, Modifier.fillMaxWidth(), onClick = act.connect)
            }
        }
        is DaemonProblem.TooOld -> {
            Notice(goatty.warningTone, "goattyd is too old", "Version ${problem.version.orEmpty()} doesn't work with this app.", R.drawable.ic_download)
            if (available != null) {
                PrimaryButton("Update", R.drawable.ic_download, Modifier.fillMaxWidth()) { act.install(false) }
                QuietButton("Update and end sessions", R.drawable.ic_circle_x, Modifier.fillMaxWidth(), danger = true, onClick = onEnd)
            } else {
                Code("goatty update")
            }
            Without(view, act)
        }
        is DaemonProblem.TooNew -> {
            Notice(
                goatty.warningTone, "Update this app", "goattyd ${problem.version.orEmpty()} on the host is newer than the app understands.", R.drawable.ic_download,
            ) { QuietButton("Try again", R.drawable.ic_refresh, onClick = act.connect) }
            Without(view, act)
        }
    }
}

/** Plain shells work whatever goattyd is there. A host that is only known over Tailscale has none. */
@Composable
private fun Without(view: HostView, act: HostActions) {
    if (view.host.way != Way.TAILSCALE) QuietButton("Use it without goattyd", R.drawable.ic_terminal, Modifier.fillMaxWidth()) { act.way(Way.SHELL) }
}

@Composable
private fun date(at: ULong): String = DateFormat.getMediumDateFormat(LocalContext.current).format(at.toLong() * 1000)
