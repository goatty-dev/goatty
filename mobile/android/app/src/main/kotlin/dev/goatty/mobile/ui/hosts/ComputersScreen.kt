package dev.goatty.mobile.ui.hosts

import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.PaneView
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Card
import dev.goatty.mobile.ui.Dot
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Line
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty

@Composable
fun ComputersScreen(state: AppState) {
    val hosts by state.core.hosts.collectAsStateWithLifecycle()
    val panes by state.core.panes.collectAsStateWithLifecycle()
    ComputersPage(
        hosts, panes,
        onHost = { h ->
            if (h.phase == Phase.Idle || h.phase is Phase.Failed) state.core.app.connect(h.host.id)
            state.go(Screen.Computer(h.host.id))
        },
        onShell = { state.openPane(it.host.id, null) },
        onEdit = { state.go(Screen.EditComputer(it.host.id)) },
        onPane = { state.go(Screen.Terminal(it.id)) },
        onClosePane = { state.closePane(it.id, false) },
        onAdd = { state.go(Screen.EditComputer(null)) },
        onKeys = { state.go(Screen.Keys) },
        onSettings = { state.go(Screen.Settings) },
    )
}

@Composable
fun ComputersPage(
    hosts: List<HostView>,
    panes: List<PaneView>,
    onHost: (HostView) -> Unit = {},
    onShell: (HostView) -> Unit = {},
    onEdit: (HostView) -> Unit = {},
    onPane: (PaneView) -> Unit = {},
    onClosePane: (PaneView) -> Unit = {},
    onAdd: () -> Unit = {},
    onKeys: () -> Unit = {},
    onSettings: () -> Unit = {},
) {
    Page(
        "goatty",
        actions = {
            IconAction(R.drawable.ic_key_round, "Keys", onClick = onKeys)
            IconAction(R.drawable.ic_sliders, "Settings", onClick = onSettings)
        },
        bottom = if (hosts.isEmpty()) null else { { PrimaryButton("Add a computer", Modifier.fillMaxWidth(), onClick = onAdd) } },
    ) {
        if (hosts.isEmpty()) {
            Welcome(onAdd)
            return@Page
        }
        if (panes.isNotEmpty()) {
            SectionTitle("Open here")
            Card {
                panes.forEachIndexed { i, p ->
                    if (i > 0) Line()
                    val host = hosts.find { it.host.id == p.hostId }?.let { hosts.nameOf(it.host) }.orEmpty()
                    Item(
                        p.title.ifBlank { p.process ?: "Shell" }, listOfNotNull(host, p.cwd?.let(::shortPath)).joinToString(" · "), detailLines = 1,
                        onClick = { onPane(p) },
                        trailing = {
                            Dot(p.color())
                            IconAction(R.drawable.ic_x, "Close here, keep it running") { onClosePane(p) }
                        },
                    )
                }
            }
        }
        SectionTitle("Computers")
        Card {
            hosts.sortedByDescending { it.host.lastUsed }.forEachIndexed { i, h ->
                if (i > 0) Line()
                Item(
                    hosts.nameOf(h.host), "${h.words()} · ${h.host.route}", detailLines = 1,
                    icon = if (h.os == "macos") R.drawable.ic_command else R.drawable.ic_monitor,
                    iconTint = h.color(),
                    onClick = { onHost(h) }, onLongClick = { onEdit(h) },
                    trailing = {
                        when (h.phase) {
                            Phase.Connected -> IconAction(R.drawable.ic_plus, "New shell on ${hosts.nameOf(h.host)}", goatty.text.c) { onShell(h) }
                            Phase.Connecting, is Phase.Reconnecting, is Phase.Installing -> Spinner()
                            else -> {}
                        }
                    },
                )
            }
        }
    }
}

@Composable
private fun Welcome(onAdd: () -> Unit) {
    Column(Modifier.fillMaxWidth().padding(vertical = 40.dp, horizontal = 12.dp), Arrangement.spacedBy(14.dp), Alignment.CenterHorizontally) {
        Image(painterResource(R.drawable.goatty), null, Modifier.size(96.dp))
        Spacer(Modifier.height(4.dp))
        Text("Your terminals, still running", style = MaterialTheme.typography.headlineMedium, color = goatty.text.c, textAlign = TextAlign.Center)
        Text(
            "goatty connects to your computer over SSH and shows the sessions goattyd keeps there. Leave, lose the network, come back: everything goes on.",
            style = MaterialTheme.typography.bodyLarge, color = goatty.muted.c, textAlign = TextAlign.Center,
        )
        Spacer(Modifier.height(8.dp))
        PrimaryButton("Add a computer", Modifier.fillMaxWidth(), onClick = onAdd)
    }
}
