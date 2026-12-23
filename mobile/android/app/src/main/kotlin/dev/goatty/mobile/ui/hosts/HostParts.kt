package dev.goatty.mobile.ui.hosts

import androidx.compose.foundation.layout.RowScope
import androidx.compose.runtime.Composable
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.goatty.mobile.R
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.ui.Fact
import dev.goatty.mobile.ui.Facts
import dev.goatty.mobile.ui.IconTile
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.shades

/** A host's sign in its own color; the dot on it says how the connection is. */
@Composable
fun HostTile(host: HostView, size: Dp = 38.dp, state: Boolean = true) {
    val (front, back) = shades(host.color.c)
    IconTile(host.icon(), front, size, back, if (state) host.color() else null)
}

/** The host something is on, marked with its color. */
@Composable
fun RowScope.HostFact(host: HostView, hosts: List<HostView>) =
    Fact(R.drawable.ic_server, hosts.nameOf(host.host), whole = true, tint = host.color.c, most = 150.dp)

/** The host and the folder something runs in. */
@Composable
fun Place(host: HostView?, hosts: List<HostView>, folder: String?, since: ULong = 0uL) = Facts {
    if (host != null) HostFact(host, hosts)
    if (!folder.isNullOrEmpty()) Fact(R.drawable.ic_folder_open, shortPath(folder), path = true)
    if (since > 0uL) Fact(R.drawable.ic_history, ago(since), whole = true)
}
