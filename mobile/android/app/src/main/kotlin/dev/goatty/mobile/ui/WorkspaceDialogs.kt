package dev.goatty.mobile.ui

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.core.Host
import dev.goatty.mobile.core.Target
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.core.WorkspaceAction
import dev.goatty.mobile.ui.hosts.computers
import dev.goatty.mobile.ui.hosts.icon
import dev.goatty.mobile.ui.hosts.lastUsed
import dev.goatty.mobile.ui.hosts.nameAbove
import dev.goatty.mobile.ui.hosts.nameOf
import dev.goatty.mobile.ui.hosts.of
import dev.goatty.mobile.ui.hosts.route

/** Questions about workspaces, wherever they come from. */
@Composable
fun WorkspaceDialogs(state: AppState) {
    val hosts by state.core.hosts.collectAsStateWithLifecycle()
    val close = { state.asking = null }
    when (val a = state.asking) {
        null -> {}
        is Asking.NewWorkspace -> {
            var host by remember(a) { mutableStateOf(a.host ?: hosts.computers().singleOrNull()?.host?.id) }
            val on = host
            if (hosts.isEmpty()) {
                state.asking = null
                state.go(Screen.AddHost)
            } else if (on == null) {
                // Closing itself after a choice isn't giving up.
                Choice("New workspace on", hosts.computers().sortedByDescending(hosts::lastUsed).map { Option(it.host.id, hosts.nameAbove(it.host, Host::route), it.host.route, it.icon()) }, null, { if (host == null) close() }) { host = it }
            } else {
                NameDialog("New workspace", "", "Workspace", hosts.of(on)?.let { "Starts with a shell on ${hosts.nameOf(it.host)}" }, "Create", close) {
                    close()
                    state.open(Target.NewWorkspace(on, it.ifBlank { null }))
                }
            }
        }
        is Asking.Rename -> NameDialog("Rename the workspace", a.name, a.name, onDismiss = close) { name ->
            close()
            if (name.isNotEmpty() && name != a.name) state.run({
                state.core.app.renameWorkspace(a.uid, name)
                state.core.reread(Topic.WORKSPACES)
            })
        }
        is Asking.Close -> {
            fun done(end: Boolean) {
                close()
                state.run({
                    state.core.app.closeWorkspace(a.uid, end)
                    state.core.reread(Topic.WORKSPACES)
                })
            }
            Ask("Close ${a.name}?", "End everything", { done(true) }, close, danger = true, dismiss = "Keep it running", onOther = { done(false) }) {
                Body("Its tabs go away on all your devices. What runs in them can end too, or keep running without a tab.")
            }
        }
        is Asking.DetachHost -> {
            val name = hosts.of(a.host)?.let { hosts.nameOf(it.host) }.orEmpty()
            Ask("Take $name out?", "Take it out", {
                close()
                state.act(WorkspaceAction.DetachHost(a.host))
            }, close) { Body("Its tabs leave this workspace and keep running on the host.") }
        }
    }
}
