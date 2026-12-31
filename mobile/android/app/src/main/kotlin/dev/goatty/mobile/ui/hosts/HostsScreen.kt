package dev.goatty.mobile.ui.hosts

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.Target
import dev.goatty.mobile.core.Way
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Empty
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.Pill
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty

@Composable
fun HostsScreen(state: AppState) {
    val hosts by state.core.hosts.collectAsStateWithLifecycle()
    HostsPage(
        hosts,
        onHost = { h ->
            if (h.phase == Phase.Idle || h.phase is Phase.Failed) state.core.app.connect(h.host.id)
            state.go(Screen.Host(h.host.id))
        },
        onShell = { state.open(Target.Shell(it.host.id, null)) },
        onEdit = { state.go(Screen.EditHost(it.host.id)) },
        onAdd = { state.go(Screen.AddHost) },
        onKeys = { state.go(Screen.Keys) },
        onShare = { state.go(Screen.ShareHosts) },
    )
}

@Composable
fun HostsPage(
    hosts: List<HostView>,
    onHost: (HostView) -> Unit = {},
    onShell: (HostView) -> Unit = {},
    onEdit: (HostView) -> Unit = {},
    onAdd: () -> Unit = {},
    onKeys: () -> Unit = {},
    onShare: () -> Unit = {},
) {
    Page(
        "Hosts", big = true,
        actions = {
            if (hosts.any { it.phase == Phase.Connected && it.host.way != Way.SHELL && it.host.id != DEMO }) IconAction(R.drawable.ic_qr_code, "Add a device to your hosts", onClick = onShare)
            IconAction(R.drawable.ic_key_round, "SSH keys", onClick = onKeys)
            if (hosts.isNotEmpty()) IconAction(R.drawable.ic_plus, "Add a host", goatty.accentText.c, onClick = onAdd)
        },
    ) {
        if (hosts.isEmpty()) {
            Empty(R.drawable.ic_server, "No hosts yet", "Any computer you reach over SSH or Tailscale.") { PrimaryButton("Add a host", R.drawable.ic_plus, onClick = onAdd) }
            return@Page
        }
        Group {
            for (h in hosts.computers()) {
                Item(
                    hosts.nameAbove(h.host, hosts::wayTo), hosts.wayTo(h.host), detailLines = 1, leading = { HostTile(h) },
                    onClick = { onHost(h) }, onLongClick = { onEdit(h) },
                    trailing = {
                        when (h.phase) {
                            Phase.Connected -> {
                                if (h.sessions.isNotEmpty()) Pill("${h.sessions.size}", icon = R.drawable.ic_square_terminal)
                                IconAction(R.drawable.ic_plus, "New shell on ${hosts.nameOf(h.host)}", goatty.text.c) { onShell(h) }
                            }
                            is Phase.Failed -> Pill("Failed", goatty.dangerTone)
                            is Phase.NeedsUser -> Pill("Sign in", goatty.warningTone)
                            is Phase.NeedsDaemon -> Pill("Set up", goatty.warningTone)
                            else -> if (h.busy) Spinner()
                        }
                    },
                )
            }
        }
    }
}
