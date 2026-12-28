package dev.goatty.mobile.ui.setup

import androidx.compose.foundation.layout.padding
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.HostSetup
import dev.goatty.mobile.core.PluginCard
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Notice
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.nameOf
import dev.goatty.mobile.ui.hosts.of

/** goatty's own plugins are being given the programs they use. */
data class Fitting(val host: String, val names: List<String>, val at: Int)

/** Comes with goatty and is on, but the host doesn't have what it uses yet. goatty can put it there. */
val PluginCard.unfitted get() = builtin && missing.isNotEmpty()

/** `fzf`, `fzf and Starship`, `fzf, Starship and 3 more`. */
fun names(all: List<String>) = when {
    all.size <= 1 -> all.firstOrNull().orEmpty()
    all.size <= 3 -> all.dropLast(1).joinToString() + " and " + all.last()
    else -> all.take(2).joinToString() + " and ${all.size - 2} more"
}

/** Offers to complete goatty's shell on a host, shows how far it is, and is nothing where nothing's missing. */
@Composable
fun ToolsNotice(state: AppState, setup: HostSetup, onLater: (() -> Unit)? = null) = ToolsNotice(
    setup.plugins.filter { it.unfitted && it.enabled }.map { it.name }, state.core.hosts.collectAsStateWithLifecycle().value.let { all -> all.of(setup.hostId)?.let { all.nameOf(it.host) } } ?: "this host", state.fitting?.takeIf { it.host == setup.hostId }, state.unfit[setup.hostId], onLater,
) { state.installTools(setup.hostId, setup.plugins.filter { it.unfitted && it.enabled }) }

@Composable
fun ToolsNotice(missing: List<String>, host: String, fitting: Fitting?, failed: String?, onLater: (() -> Unit)? = null, onInstall: () -> Unit) {
    when {
        fitting != null -> Notice(
            goatty.accentTone, "Installing ${fitting.names[fitting.at]}", if (fitting.names.size > 1) "${fitting.at + 1} of ${fitting.names.size}" else null, R.drawable.ic_download,
        ) { LinearProgressIndicator(Modifier.weight(1f).align(Alignment.CenterVertically).padding(vertical = 8.dp)) }
        missing.isEmpty() -> {}
        failed != null -> Notice(goatty.warningTone, "Couldn't install ${names(missing)}", failed, R.drawable.ic_triangle_alert) { QuietButton("Try again", R.drawable.ic_refresh, onClick = onInstall) }
        else -> Notice(goatty.accentTone, "Complete goatty's shell", "${names(missing)} ${if (missing.size == 1) "isn't" else "aren't"} on $host yet.", R.drawable.ic_puzzle) {
            QuietButton("Install", R.drawable.ic_download, onClick = onInstall)
            if (onLater != null) QuietButton("Not now", R.drawable.ic_x, onClick = onLater)
        }
    }
}
