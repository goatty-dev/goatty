package dev.goatty.mobile.ui.hosts

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.PaneView
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.ProgramState
import dev.goatty.mobile.core.SessionView
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Brand
import dev.goatty.mobile.ui.Fact
import dev.goatty.mobile.ui.Facts
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.IconTile
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Logo
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.Pill
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty

/** Where the app starts: back into what's open, or into something new. */
@Composable
fun HomeScreen(state: AppState) {
    val hosts by state.core.hosts.collectAsStateWithLifecycle()
    val panes by state.core.panes.collectAsStateWithLifecycle()
    HomePage(
        hosts, panes,
        onPane = { state.go(Screen.Terminal(it.id)) },
        onClosePane = { state.closePane(it.id, false) },
        onSession = { h, s -> state.openPane(h.host.id, s.id) },
        onHost = { h ->
            if (h.phase == Phase.Connected) {
                state.openPane(h.host.id, null)
            } else {
                if (h.phase == Phase.Idle || h.phase is Phase.Failed) state.core.app.connect(h.host.id)
                state.go(Screen.Host(h.host.id))
            }
        },
        onAdd = { state.go(Screen.EditHost(null)) },
    )
}

/** Hosts offered for a new shell; all of them are one tap away in the navigation bar. */
private const val QUICK_HOSTS = 4

@Composable
fun HomePage(
    hosts: List<HostView>,
    panes: List<PaneView>,
    onPane: (PaneView) -> Unit = {},
    onClosePane: (PaneView) -> Unit = {},
    onSession: (HostView, SessionView) -> Unit = { _, _ -> },
    onHost: (HostView) -> Unit = {},
    onAdd: () -> Unit = {},
) {
    Page("goatty", big = true, brand = { Brand() }) {
        if (hosts.isEmpty()) {
            Welcome(onAdd)
            return@Page
        }
        if (panes.isNotEmpty()) {
            SectionTitle("Open")
            Group {
                for (p in panes) {
                    Item(
                        p.title.ifBlank { p.process ?: "Shell" },
                        leading = { IconTile(if (p.report != null) R.drawable.ic_bot else R.drawable.ic_square_terminal, badge = p.color()) },
                        below = { Place(hosts.find { it.host.id == p.hostId }?.let { hosts.nameOf(it.host) }, p.cwd) },
                        onClick = { onPane(p) },
                        trailing = {
                            when (p.report?.state) {
                                ProgramState.BLOCKED -> Pill("Needs you", goatty.warningTone)
                                ProgramState.WORKING -> Pill("Working", goatty.accentTone)
                                ProgramState.ERROR -> Pill("Failed", goatty.dangerTone)
                                else -> {}
                            }
                            IconAction(R.drawable.ic_x, "Close the tab, keep it running") { onClosePane(p) }
                        },
                    )
                }
            }
        }
        val running = hosts.filter { it.phase == Phase.Connected }.flatMap { h -> h.sessions.filter { it.pane == null }.sortedByDescending { it.id }.map { h to it } }
        if (running.isNotEmpty()) {
            SectionTitle("Still running")
            Group {
                for ((h, s) in running) {
                    Item(
                        s.name(), leading = { IconTile(R.drawable.ic_terminal, goatty.muted.c) }, below = { Place(hosts.nameOf(h.host), s.cwd) },
                        onClick = { onSession(h, s) },
                        trailing = if (s.attached > 0u) { { Pill("In use") } } else null,
                    )
                }
            }
        }
        SectionTitle("New shell")
        Group {
            for (h in hosts.sortedByDescending { it.host.lastUsed }.take(QUICK_HOSTS)) {
                Item(
                    hosts.nameOf(h.host), h.words().takeIf { h.phase != Phase.Connected }, leading = { IconTile(h.icon(), badge = h.color()) }, onClick = { onHost(h) },
                    trailing = { if (h.busy) Spinner() else Glyph(if (h.phase == Phase.Connected) R.drawable.ic_plus else R.drawable.ic_plug, null, 20.dp) },
                )
            }
        }
    }
}

/** The host and the folder something runs in. */
@Composable
private fun Place(host: String?, folder: String?) = Facts {
    if (!host.isNullOrEmpty()) Fact(R.drawable.ic_server, host)
    if (!folder.isNullOrEmpty()) Fact(R.drawable.ic_folder_open, shortPath(folder))
}

@Composable
fun Welcome(onAdd: () -> Unit) {
    Column(Modifier.fillMaxWidth().padding(vertical = 56.dp, horizontal = 12.dp), Arrangement.spacedBy(12.dp), Alignment.CenterHorizontally) {
        Logo(112.dp)
        Spacer(Modifier.height(4.dp))
        Text("Your terminals, still running", style = MaterialTheme.typography.headlineMedium, color = goatty.text.c, textAlign = TextAlign.Center)
        Text(
            "Connect to a computer over SSH. What you start there keeps going when you leave.",
            style = MaterialTheme.typography.bodyLarge, color = goatty.muted.c, textAlign = TextAlign.Center,
        )
        Spacer(Modifier.height(12.dp))
        PrimaryButton("Add a host", R.drawable.ic_plus, Modifier.fillMaxWidth(), onClick = onAdd)
    }
}
