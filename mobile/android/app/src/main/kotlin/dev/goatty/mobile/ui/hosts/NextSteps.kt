package dev.goatty.mobile.ui.hosts

import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.HostIcon
import dev.goatty.mobile.core.HostTailscale
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.core.Way
import dev.goatty.mobile.core.hostIcons
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Leads
import dev.goatty.mobile.ui.Notice
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.SwitchItem
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.words
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** One of the icons a host can have, by the name every goatty knows it by. */
@DrawableRes
fun hostIcon(name: String): Int = when (name) {
    "laptop" -> R.drawable.ic_laptop
    "pc-case" -> R.drawable.ic_pc_case
    "server" -> R.drawable.ic_server
    "cloud" -> R.drawable.ic_cloud
    "house" -> R.drawable.ic_house
    "briefcase" -> R.drawable.ic_briefcase
    "database" -> R.drawable.ic_database
    "hard-drive" -> R.drawable.ic_hard_drive
    "cpu" -> R.drawable.ic_cpu
    "router" -> R.drawable.ic_router
    "container" -> R.drawable.ic_container
    "globe" -> R.drawable.ic_globe
    "shield" -> R.drawable.ic_shield
    "flask-conical" -> R.drawable.ic_flask_conical
    "code" -> R.drawable.ic_code
    "bot" -> R.drawable.ic_bot
    "gamepad-2" -> R.drawable.ic_gamepad_2
    "tv" -> R.drawable.ic_tv
    "printer" -> R.drawable.ic_printer
    "camera" -> R.drawable.ic_camera
    "music" -> R.drawable.ic_music
    "rocket" -> R.drawable.ic_rocket
    "star" -> R.drawable.ic_star
    "linux" -> R.drawable.ic_linux
    "command" -> R.drawable.ic_command
    else -> R.drawable.ic_monitor
}

/** How a host looks and what this phone may do there. [fresh]: right after pairing. */
@Composable
fun NextStepsScreen(state: AppState, id: String, fresh: Boolean) {
    val hosts by state.core.hosts.collectAsStateWithLifecycle()
    val view = hosts.of(id)
    if (view == null) {
        LaunchedEffect(Unit) { state.back() }
        return
    }
    val app = state.core.app
    val connected = view.phase == Phase.Connected
    var access by remember { mutableStateOf<HostTailscale?>(null) }
    var busy by remember { mutableStateOf(false) }
    LaunchedEffect(id, connected) {
        if (connected && view.host.way != Way.SHELL && view.host.id != DEMO) access = withContext(Dispatchers.IO) { runCatching { app.hostTailscale(id) } }.getOrNull()
    }
    NextStepsPage(
        view, hosts.nameOf(view.host), fresh, access, busy,
        onIcon = { state.run({ app.setHostIcon(id, it); state.core.reread(Topic.HOSTS) }) },
        onColor = { state.run({ app.setHostColor(id, it); state.core.reread(Topic.HOSTS) }) },
        onShare = { me, on ->
            busy = true
            state.run({ app.letShare(id, me, on) }, done = {
                busy = false
                access = it
            }, failed = {
                busy = false
                state.say(it.words())
            })
        },
        onUpdate = { app.installDaemon(id, false) },
        onDone = { if (fresh) state.replace(Screen.Host(id)) else state.back() },
        onBack = { state.back() },
    )
}

@Composable
fun NextStepsPage(
    view: HostView, name: String, fresh: Boolean = false, access: HostTailscale? = null, busy: Boolean = false,
    onIcon: (String?) -> Unit = {}, onColor: (UByte?) -> Unit = {},
    /** Whether this phone, by its key there, may add other devices. */
    onShare: (String, Boolean) -> Unit = { _, _ -> },
    onUpdate: () -> Unit = {}, onDone: () -> Unit = {}, onBack: () -> Unit = {},
) {
    Page(if (fresh) "Paired with $name" else name, onBack, bottom = if (fresh) { { PrimaryButton("Done", R.drawable.ic_check, Modifier.fillMaxWidth(), onClick = onDone) } } else null) {
        if (fresh) Body("You can change all of this later on the host's page.", goatty.muted.c)
        SectionTitle("Icon")
        Look { IconChoices(view, onIcon) }
        SectionTitle("Color")
        Look { ColorChoices(view, onColor) }
        Body("Every goatty that knows $name shows it like this.", goatty.muted.c)
        val me = access?.devices?.find { it.thisPhone }
        if (me != null) {
            SectionTitle("Access")
            Group {
                SwitchItem(
                    "Add other devices from this phone",
                    when {
                        !access.knowsAccess -> "Update goatty there to choose this"
                        access.mayAllowItself -> "It can then show codes that let them open $name"
                        access.mayShare -> "Only $name itself can change this"
                        else -> "Allow it on $name, in its settings under Network"
                    },
                    access.mayShare, R.drawable.ic_qr_code, enabled = access.mayAllowItself && !busy,
                ) { onShare(me.key, it) }
            }
        }
        val phase = view.phase
        when {
            phase is Phase.Installing -> Group { Item(phase.step.words(), icon = R.drawable.ic_download) }
            phase == Phase.Connected && view.updateAvailable -> {
                SectionTitle("Update")
                Notice(goatty.accentTone, "Update goattyd on $name?", "This app has a newer version. Your sessions keep running.", R.drawable.ic_download) {
                    QuietButton("Update", R.drawable.ic_download, onClick = onUpdate)
                }
            }
        }
    }
}

@Composable
private fun Look(content: @Composable () -> Unit) =
    Box(Modifier.fillMaxWidth().clip(MaterialTheme.shapes.large).background(goatty.card.c).padding(12.dp)) { content() }

@Composable
private fun IconChoices(view: HostView, onPick: (String?) -> Unit) = Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
    val icons = remember { hostIcons() }
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val columns = (maxWidth / 52.dp).toInt().coerceIn(1, icons.size)
        Column(Modifier.selectableGroup(), Arrangement.spacedBy(4.dp)) {
            for (row in icons.chunked(columns)) Row(Modifier.fillMaxWidth()) {
                for (icon in row) Box(Modifier.weight(1f), Alignment.Center) { IconChoice(icon, view.icon == icon.name) { onPick(icon.name) } }
                // The last row stays in line with those above.
                if (row.size < columns) Spacer(Modifier.weight((columns - row.size).toFloat()))
            }
        }
    }
    if (view.iconChosen) QuietButton("Use the icon of its system", R.drawable.ic_rotate_ccw, Modifier.fillMaxWidth()) { onPick(null) }
}

@Composable
private fun IconChoice(icon: HostIcon, on: Boolean, onPick: () -> Unit) = Box(
    Modifier.size(48.dp).clip(MaterialTheme.shapes.medium).background(if (on) goatty.accentSoft.c else goatty.card.c)
        .selectable(on, role = Role.RadioButton, onClick = onPick).semantics { contentDescription = icon.label },
    Alignment.Center,
) { Glyph(hostIcon(icon.name), null, 22.dp, if (on) goatty.accentText.c else goatty.text.c) }

@Composable
private fun ColorChoices(view: HostView, onPick: (UByte?) -> Unit) = Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
    Column(Modifier.selectableGroup()) {
        for (row in listOf(1..6, 9..14)) Row(Modifier.fillMaxWidth(), Arrangement.SpaceBetween) {
            for (c in row) {
                val on = goatty.terminal[c] == view.color
                Box(
                    Modifier.size(48.dp).clip(CircleShape).selectable(on, role = Role.RadioButton) { onPick(c.toUByte()) }
                        .semantics { contentDescription = COLORS[c - 1] }.padding(6.dp).background(goatty.terminal[c].c, CircleShape),
                    Alignment.Center,
                ) { if (on) Glyph(R.drawable.ic_check, null, 18.dp, goatty.bg.c) }
            }
        }
    }
    QuietButton("Pick one for me", R.drawable.ic_palette, Modifier.fillMaxWidth()) { onPick(null) }
}

/** What a screen reader says for the theme's colors 1 to 14. */
private val COLORS = listOf("Red", "Green", "Yellow", "Blue", "Magenta", "Cyan").let { it + listOf("White", "Gray") + it.map { c -> "Bright ${c.lowercase()}" } }

/** After a code for several hosts: those that are paired now, and what went wrong. */
@Composable
fun PairedScreen(state: AppState, ids: List<String>, problems: List<String>) {
    val hosts by state.core.hosts.collectAsStateWithLifecycle()
    PairedPage(
        ids.mapNotNull { id -> hosts.of(id)?.let { it to hosts.nameOf(it.host) } }, problems,
        onHost = { state.go(Screen.NextSteps(it.host.id, false)) }, onDone = { state.replace(Screen.Hosts) }, onBack = { state.back() },
    )
}

@Composable
fun PairedPage(hosts: List<Pair<HostView, String>>, problems: List<String>, onHost: (HostView) -> Unit = {}, onDone: () -> Unit = {}, onBack: () -> Unit = {}) {
    Page(if (hosts.size == 1) "Paired with ${hosts[0].second}" else "Paired with ${hosts.size} hosts", onBack, bottom = { PrimaryButton("Done", R.drawable.ic_check, Modifier.fillMaxWidth(), onClick = onDone) }) {
        for (p in problems) Notice(goatty.warningTone, "One didn't work", p, R.drawable.ic_triangle_alert)
        SectionTitle("Look and access")
        Group {
            for ((h, name) in hosts) Item(name, h.words(), detailLines = 1, leading = { HostTile(h) }, onClick = { onHost(h) }, trailing = { Leads() })
        }
    }
}
