package dev.goatty.mobile.ui.setup

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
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
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.NewDevice
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.SharedValue
import dev.goatty.mobile.core.Standing
import dev.goatty.mobile.core.SyncConflict
import dev.goatty.mobile.core.SyncHost
import dev.goatty.mobile.core.SyncOffer
import dev.goatty.mobile.core.SyncView
import dev.goatty.mobile.core.TrustReview
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.Choice
import dev.goatty.mobile.ui.ChoiceItem
import dev.goatty.mobile.ui.Empty
import dev.goatty.mobile.ui.Flip
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.IconTile
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Leads
import dev.goatty.mobile.ui.Menu
import dev.goatty.mobile.ui.MenuItem
import dev.goatty.mobile.ui.Notice
import dev.goatty.mobile.ui.Option
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.Pill
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.SwitchItem
import dev.goatty.mobile.ui.back
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.front
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.ago
import dev.goatty.mobile.ui.settings.count
import dev.goatty.mobile.ui.words

/** What the Sync page can do. Every one says what went wrong by itself. */
class SyncActions(
    val again: () -> Unit = {},
    val join: (SyncOffer) -> Unit = {},
    val start: (SyncHost) -> Unit = {},
    val stop: () -> Unit = {},
    val turn: (SyncHost, Boolean) -> Unit = { _, _ -> },
    val settle: (String?, String) -> Unit = { _, _ -> },
    val local: (SyncHost, Boolean) -> Unit = { _, _ -> },
    val go: (Screen) -> Unit = {},
    val review: (SyncHost) -> Unit = {},
)

/** Turning a host on may need an answer first. */
private sealed interface Turning {
    data class Differs(val host: SyncHost, val what: List<String>) : Turning
    data class Elsewhere(val host: SyncHost) : Turning
}

/** Share a host's settings, or let it keep its own. Asks first where something would be lost. */
@Composable
private fun rememberTurn(state: AppState): (SyncHost, Boolean) -> Unit {
    val app = state.core.app
    var asking by remember { mutableStateOf<Turning?>(null) }
    fun follow(h: SyncHost, keep: Boolean) = state.sync { app.followSync(h.device, keep) }
    when (val a = asking) {
        is Turning.Differs -> Choice(
            "${a.host.name} has its own settings",
            listOf(
                Option(true, "Keep what it has set", a.what.joinToString(", "), R.drawable.ic_hand),
                Option(false, "Replace it", "It gets what the others have", R.drawable.ic_replace),
            ),
            null, { asking = null },
        ) { follow(a.host, it) }
        is Turning.Elsewhere -> Ask("Combine both?", "Combine", { asking = null; follow(a.host, false) }, { asking = null }) {
            Body("${a.host.name} already shares settings with others. Together they become one setup. Where they differ, you choose.")
        }
        null -> {}
    }
    return { h, on ->
        when {
            !on -> state.sync("${h.name} keeps what it has now") { app.leaveSync(h.device) }
            h.standing == Standing.ELSEWHERE -> asking = Turning.Elsewhere(h)
            !h.connected -> follow(h, true)
            else -> state.run({ app.syncDifferences(h.device) }, { if (it.isEmpty()) follow(h, false) else asking = Turning.Differs(h, it) })
        }
    }
}

/** Something about shared settings that takes a while. */
fun AppState.sync(said: String? = null, done: () -> Unit = {}, work: () -> Unit) {
    syncing++
    run({ work() }, {
        syncing--
        said?.let(::say)
        done()
    }, {
        syncing--
        say(it.words())
    })
}

@Composable
fun SyncScreen(state: AppState) {
    val app = state.core.app
    val view by state.core.sync.collectAsStateWithLifecycle()
    val hosts by state.core.hosts.collectAsStateWithLifecycle()
    val connected = hosts.filter { it.phase == Phase.Connected }.map { it.host.id }
    LaunchedEffect(connected) { state.run({ app.syncNow() }) }
    val turn = rememberTurn(state)
    var stopping by remember { mutableStateOf(false) }
    if (stopping) Ask("Stop on this phone?", "Stop", { stopping = false; state.sync { app.stopSync() } }, { stopping = false }) {
        Body("Your hosts go on sharing. A change on this phone then counts for one host only.")
    }
    Page("Sync", { state.back() }) {
        SyncPage(
            view, state.syncing > 0, state.setupHost,
            SyncActions(
                again = { state.run({ app.syncNow() }) },
                join = { o -> state.sync("Changes here now reach ${names(o.hosts)}") { app.joinSync(o.device) } },
                start = { h -> state.sync { app.startSync(h.hostId.orEmpty()) } },
                stop = { stopping = true },
                turn = turn,
                settle = { key, device -> state.sync { app.settleConflict(key, device) } },
                local = { h, share -> state.sync { app.settleLocal(h.device, share) } },
                go = state::go,
                review = { h ->
                    state.setupHost = h.hostId
                    state.go(Screen.Plugins)
                },
            ),
        )
    }
}

@Composable
fun SyncPage(view: SyncView, busy: Boolean = false, preferred: String? = null, on: SyncActions = SyncActions()) {
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        when {
            view.on -> Shared(view, busy, on)
            view.offers.isNotEmpty() -> Offers(view, busy, on)
            else -> Start(view, busy, preferred, on)
        }
    }
}

/** Hosts share settings already, set up on a computer. */
@Composable
private fun Offers(view: SyncView, busy: Boolean, on: SyncActions) {
    for (o in view.offers) {
        val by = o.by.filter { it !in o.hosts }
        Empty(
            R.drawable.ic_arrow_left_right, if (o.hosts.size == 1) "${o.hosts[0]} shares its settings" else "${names(o.hosts)} share settings",
            (if (by.isEmpty()) "" else "Set up by ${names(by)}. ") + "Join, and what you change on this phone reaches all of them.",
        ) { PrimaryButton("Join", R.drawable.ic_arrow_left_right, enabled = !busy, busy = busy) { on.join(o) } }
    }
}

@Composable
private fun Start(view: SyncView, busy: Boolean, preferred: String?, on: SyncActions) {
    val ready = view.hosts.filter { it.connected && it.standing == Standing.UNDECIDED }
    Empty(R.drawable.ic_arrow_left_right, "One setup for all your hosts", "The same prompt, aliases, snippets and plugins everywhere. Change something once, and every host gets it.")
    if (ready.isEmpty()) {
        if (view.busy || view.hosts.any { it.connected && it.standing == Standing.AWAY }) Waiting("Asking your hosts")
        else Notice(goatty.accentTone, "Connect to a host first", "Its settings are what the others get.", R.drawable.ic_plug) { QuietButton("Show hosts", R.drawable.ic_server) { on.go(Screen.Hosts) } }
        return
    }
    var picked by remember { mutableStateOf<String?>(null) }
    val from = ready.find { it.hostId == picked } ?: ready.find { it.hostId == preferred } ?: ready[0]
    SectionTitle("Start with the settings of")
    Group { for (h in ready) ChoiceItem(h.name, null, h === from) { picked = h.hostId } }
    PrimaryButton("Start with ${from.name}", R.drawable.ic_arrow_left_right, Modifier.fillMaxWidth(), enabled = !busy, busy = busy) { on.start(from) }
    Body("Nothing changes there. Next you choose who shares it.", goatty.muted.c)
}

@Composable
private fun Shared(view: SyncView, busy: Boolean, on: SyncActions) {
    val following = view.hosts.filter { it.follows }
    val waiting = following.filter { it.standing != Standing.SYNCED }
    val working = busy || view.busy
    val news = view.news()
    Group {
        Item(
            when {
                working -> "Syncing"
                news?.second == true -> news.first
                following.isEmpty() -> "No host shares yet"
                waiting.isEmpty() -> "Everything is up to date"
                waiting.size == 1 -> "Waiting for ${waiting[0].name}"
                else -> "Waiting for ${waiting.size} hosts"
            },
            if (following.isEmpty() || (following.size == 1 && view.hosts.any { it.standing == Standing.UNDECIDED })) "Turn on the hosts that should share" else count(following.size, "host", "") + if (following.size == 1) " shares its setup" else " share one setup",
            leading = {
                val fine = waiting.isEmpty() && news?.second != true
                IconTile(if (fine) R.drawable.ic_check else R.drawable.ic_arrow_left_right, if (fine) goatty.success.c else goatty.text.c, badge = if (news?.second == true) goatty.warning.c else null)
            },
        ) { if (working) Box(Modifier.size(48.dp).semantics { contentDescription = "Working" }, Alignment.Center) { Spinner(20.dp) } else IconAction(R.drawable.ic_refresh, "Sync now", onClick = on.again) }
    }
    if (view.conflicts.isNotEmpty()) Conflicts(view.conflicts, on)
    Yours(view, on)
    SectionTitle("Hosts")
    Group { for (h in view.hosts) HostRow(h, on, working) }
    if (view.trusted.isNotEmpty()) {
        SectionTitle("Who can change them")
        Group { for (d in view.trusted) Item(if (d.thisPhone) "This phone" else d.name, "Key ${d.device.take(8)}", if (d.thisPhone) R.drawable.ic_smartphone else R.drawable.ic_laptop) }
    }
    Group { Item("Stop on this phone", "Your hosts go on sharing", R.drawable.ic_unlink, onClick = on.stop) }
}

@Composable
private fun HostRow(h: SyncHost, on: SyncActions, working: Boolean) {
    val can = !h.busy && h.device.isNotEmpty() && h.standing != Standing.TOO_OLD
    Item(h.name, if (working && h.connected && h.standing == Standing.WAITING && h.problem == null) "Getting the changes" else h.words(), onClick = if (h.device.isEmpty()) null else ({ on.go(Screen.SyncHost(h.device)) }), trailing = {
        if (h.busy) Spinner(18.dp) else if (h.device.isNotEmpty()) Glyph(R.drawable.ic_chevron_right, null, 18.dp, goatty.faint.c)
        Flip(h.follows, { on.turn(h, it) }, Modifier.semantics { contentDescription = "Share settings with ${h.name}" }, enabled = can)
    })
}

/** What's worth knowing before the page is opened, and whether something waits for the user. */
fun SyncView.news(): Pair<String, Boolean>? {
    val waiting = conflicts.size + devices.count { !it.ignored } + hosts.count { it.follows && (it.local.isNotEmpty() || it.reviews.isNotEmpty()) }
    val following = hosts.count { it.follows }
    return when {
        waiting > 0 -> (if (waiting == 1) "1 thing waits for you" else "$waiting things wait for you") to true
        on && following > 1 -> "$following hosts share one setup" to false
        offers.isNotEmpty() -> "Your hosts share settings already" to false
        else -> null
    }
}

/** How it stands, on one line. */
fun SyncHost.words(): String = when (standing) {
    Standing.SYNCED -> if (own.isEmpty()) "Up to date" else "Up to date, ${count(own.size, "setting", "")} of its own"
    Standing.WAITING -> if (!connected) "Gets changes when it connects" else if (busy) "Getting the changes" else problem ?: "Hasn't got everything yet"
    Standing.SEPARATE -> "Keeps its own settings"
    Standing.UNDECIDED -> "Has its own settings"
    Standing.ELSEWHERE -> "Shares settings with others"
    Standing.AWAY -> if (follows) "Shares, but this phone can't reach it" else "Not connected"
    Standing.TOO_OLD -> "Its goattyd needs an update"
}

/** Settings that were changed on two devices at the same time. */
@Composable
private fun Conflicts(all: List<SyncConflict>, on: SyncActions) {
    var open by remember { mutableStateOf<SyncConflict?>(null) }
    var from by remember { mutableStateOf(false) }
    SectionTitle("Changed on two devices")
    Body("Hosts keep what they have until you choose.", goatty.muted.c)
    Group {
        for (c in all) Item(
            c.name + (c.host?.let { " on $it" } ?: ""), c.sides.joinToString("\n") { "${it.by}: ${it.value}" }, R.drawable.ic_triangle_alert, goatty.warningTone.front,
            onClick = { open = c }, detailLines = 4, trailing = { Leads() },
        )
        if (all.size > 1) Item("Take all from one device", null, R.drawable.ic_check, onClick = { from = true })
    }
    open?.let { c ->
        Choice("${c.name} on ${c.host ?: "all hosts"}", c.sides.map { Option(it.device, it.value, "${it.by}, ${ago(it.at)}") }, null, { open = null }) { on.settle(c.key, it) }
    }
    if (from) {
        val devices = all.flatMap { it.sides }.distinctBy { it.device }
        Choice("Take all from", devices.map { d -> Option(d.device, d.by, count(all.count { c -> c.sides.any { it.device == d.device } }, "setting", "")) }, null, { from = false }) { on.settle(null, it) }
    }
}

/** What only the user can decide. */
@Composable
private fun Yours(view: SyncView, on: SyncActions) {
    val (ignored, new) = view.devices.partition { it.ignored }
    val local = view.hosts.filter { it.local.isNotEmpty() && it.follows }
    val reviews = view.hosts.filter { it.reviews.isNotEmpty() && it.follows }
    var asking by remember { mutableStateOf<SyncHost?>(null) }
    if (new.isNotEmpty() || local.isNotEmpty() || reviews.isNotEmpty()) {
        SectionTitle("For you to decide")
        Group {
            for (d in new) DeviceRow(d, on)
            for (h in local) Item("Changed on ${h.name} itself", h.local.singleOrNull()?.let { "${it.name}, now ${it.value}" } ?: brief(h.local), R.drawable.ic_square_terminal, onClick = { asking = h }, trailing = { Leads() })
            for (h in reviews) Item("${names(h.reviews.map { it.plugin })} on ${h.name}", h.reviews.first().why, R.drawable.ic_puzzle, onClick = if (h.hostId == null) null else ({ on.review(h) }), trailing = { Leads() })
        }
    }
    if (ignored.isNotEmpty()) {
        SectionTitle("Ignored devices")
        Group { for (d in ignored) DeviceRow(d, on) }
    }
    asking?.let { h ->
        val one = h.local.singleOrNull()
        // Those with a value of their own don't change either way.
        val apart = one?.let { o -> view.hosts.filter { x -> x.follows && x.device != h.device && (x.own + x.local).any { it.key == o.key } } }.orEmpty()
        val but = if (apart.isEmpty()) "" else "\nBut not ${names(apart.map { it.name })}, with ${if (apart.size == 1) "its" else "their"} own value"
        Choice(
            one?.name ?: "${h.local.size} changes on ${h.name}",
            listOf(
                Option(true, "Use it on all hosts", one?.let { "They change from ${it.shared} to ${it.value}$but" } ?: h.local.joinToString("\n") { "${it.name}: ${it.value}, was ${it.shared}" }, R.drawable.ic_arrow_left_right),
                Option(false, "Keep it on ${h.name} only", one?.let { "What all share stays ${it.shared}" } ?: "The others stay as they are", R.drawable.ic_server),
            ),
            null, { asking = null },
        ) { on.local(h, it) }
    }
}

private fun brief(all: List<SharedValue>) = all.take(2).joinToString(", ") { it.name } + if (all.size > 2) " and ${all.size - 2} more" else ""

@Composable
private fun DeviceRow(d: NewDevice, on: SyncActions) =
    Item(d.name, if (d.ignored) "Ignored on this phone" else "New, not trusted yet", R.drawable.ic_laptop, onClick = { on.go(Screen.TrustDevice(d.device)) }, trailing = { Leads() })

// ---- one host ----

@Composable
fun SyncHostScreen(state: AppState, device: String) {
    val view by state.core.sync.collectAsStateWithLifecycle()
    val h = view.hosts.find { it.device == device }
    val turn = rememberTurn(state)
    Page(h?.name ?: "Host", { state.back() }) {
        if (h == null) Empty(R.drawable.ic_server, "This host is gone")
        else SyncHostPage(h, view.on, state.syncing > 0, { turn(h, it) }) { v -> state.sync { state.core.app.dropOwn(h.device, v.key) } }
    }
}

@Composable
fun SyncHostPage(h: SyncHost, on: Boolean, busy: Boolean = false, onTurn: (Boolean) -> Unit = {}, onDrop: (SharedValue) -> Unit = {}) {
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        if (h.problem != null && h.follows) Notice(goatty.warningTone, "Not everything arrived", h.problem, R.drawable.ic_triangle_alert)
        Group {
            SwitchItem("Share settings", if (h.follows && h.problem != null) "Hasn't got everything yet" else h.words(), h.follows, enabled = on && !busy && h.standing != Standing.TOO_OLD, onChange = onTurn)
            h.synced?.let { Item("Last checked", ago(it)) }
        }
        if (!h.follows) return@Column
        SectionTitle("Different on this host")
        if (h.own.isEmpty()) {
            Body("Nothing. To change something for ${h.name} only, pick it at the top of a settings page.", goatty.muted.c)
            return@Column
        }
        Group {
            for (v in h.own) Item(v.name, "${v.value}\nOn the others: ${v.shared}", detailLines = 3) {
                var open by remember { mutableStateOf(false) }
                Box {
                    IconAction(R.drawable.ic_ellipsis, "More for ${v.name}", enabled = !busy) { open = true }
                    Menu(open, { open = false }) { MenuItem("Use the shared value", R.drawable.ic_rotate_ccw) { open = false; onDrop(v) } }
                }
            }
        }
    }
}

// ---- a new device ----

@Composable
fun TrustDeviceScreen(state: AppState, device: String) {
    val app = state.core.app
    val view by state.core.sync.collectAsStateWithLifecycle()
    var review by remember { mutableStateOf<TrustReview?>(null) }
    // Its changes may become more while the user looks.
    val of = view.devices.find { it.device == device }
    LaunchedEffect(device, of?.changes) { if (of != null) state.run({ app.reviewDevice(device) }, { review = it }) }
    Page(review?.name ?: "New device", { state.back() }) {
        val r = review
        if (r == null) Waiting("Comparing the settings")
        else TrustPage(r, device, of?.ignored == true, state.syncing > 0, {
            app.ignoreDevice(device, !(of?.ignored ?: false))
            state.back()
        }) { theirs -> state.sync("${r.name} is trusted", { state.back() }) { app.trustDevice(device, theirs) } }
    }
}

@Composable
fun TrustPage(r: TrustReview, device: String, ignored: Boolean = false, busy: Boolean = false, onIgnore: () -> Unit = {}, onTrust: (Boolean) -> Unit = {}) {
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Notice(
            goatty.accentTone, "Is this one of yours?",
            "Once you trust ${r.name}, it can change the shell settings of all hosts that share them." + if (r.others.isEmpty()) "" else " So can ${names(r.others)}, which it trusts.", R.drawable.ic_laptop,
        )
        if (r.acceptedBy.isNotEmpty()) Notice(goatty.warningTone, "${names(r.acceptedBy)} already ${if (r.acceptedBy.size == 1) "uses" else "use"} its changes", "It signed in there. Trusting it brings them to all hosts.", R.drawable.ic_info)
        Group { Item("Its key begins with ${device.take(8)}", "To compare, run goattyd sync status on that computer. A phone shows its own on the Sync page.", R.drawable.ic_key_round) }
        if (r.changes.isEmpty()) {
            Body("Its settings are the same as yours. Nothing changes now.", goatty.muted.c)
            PrimaryButton("Trust it", R.drawable.ic_shield_check, Modifier.fillMaxWidth(), !busy, busy) { onTrust(true) }
        } else {
            SectionTitle(count(r.changes.size, "setting", "") + if (r.changes.size == 1) " differs" else " differ")
            Group {
                for (c in r.changes) Item(c.name + (c.host?.let { " on $it" } ?: ""), below = {
                    Side("This phone", c.here)
                    Side(r.name, c.theirs)
                }) { if (c.both) Pill("Both changed it", goatty.warningTone) }
            }
            PrimaryButton("Trust and use its settings", R.drawable.ic_shield_check, Modifier.fillMaxWidth(), !busy, busy) { onTrust(true) }
            QuietButton("Trust, but keep the current ones", R.drawable.ic_hand, Modifier.fillMaxWidth(), enabled = !busy) { onTrust(false) }
        }
        if (!ignored) Body("Ignored, this phone stops asking. Hosts that use its changes go on doing so. You can trust it later.", goatty.muted.c)
        QuietButton(if (ignored) "Ask about it again" else "Ignore it", if (ignored) R.drawable.ic_eye else R.drawable.ic_eye_off, Modifier.fillMaxWidth(), enabled = !busy, onClick = onIgnore)
    }
}

@Composable
private fun Side(who: String, value: String) = Text("$who: $value", color = goatty.muted.c, style = MaterialTheme.typography.bodyMedium, maxLines = 2)
