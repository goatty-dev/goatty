package dev.goatty.mobile.ui.hosts

import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import dev.goatty.mobile.R
import dev.goatty.mobile.core.FailureKind
import dev.goatty.mobile.core.Host
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.InstallStep
import dev.goatty.mobile.core.PaneLink
import dev.goatty.mobile.core.PaneView
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.ProgramState
import dev.goatty.mobile.core.SessionView
import dev.goatty.mobile.core.Way
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.nameOf

val Host.label get() = name.ifBlank { address }

/** The same for all that lead to one computer. */
private val HostView.group get() = computer.ifEmpty { host.id }

/** Each computer once, by the connection to show for it. */
fun List<HostView>.computers(): List<HostView> = groupBy { it.group }.values.map { ways -> ways.find { it.front } ?: ways[0] }

/** The connections to the computer that [id] is one of. */
fun List<HostView>.ways(id: String): List<HostView> = computerOf(id).let { group -> filter { it.group == group } }

/** What stays the same for a computer, whichever connection is in use. */
fun List<HostView>.computerOf(id: String): String = find { it.host.id == id }?.group ?: id

/** The connection to show for the computer that [id] leads to. */
fun List<HostView>.of(id: String?): HostView? = id?.let { ways(it) }?.let { ways -> ways.find { it.front } ?: ways.firstOrNull() }

/** When the computer was last used, over whichever connection. */
fun List<HostView>.lastUsed(host: HostView): ULong = ways(host.host.id).maxOfOrNull { it.host.lastUsed } ?: host.host.lastUsed

/** The first connection stands for its computer, with the name that all of them have. */
private fun List<HostView>.first(host: Host): Host {
    val ways = ways(host.id).map { it.host }
    val first = ways.firstOrNull() ?: return host
    return first.copy(name = (ways.find { it.name.isNotBlank() } ?: first).label)
}

/** Its name. When others have the same one, with the least that tells it apart: `box (SSH)`. */
fun List<HostView>.nameOf(host: Host): String {
    val one = first(host)
    val same = namesakes(one)
    if (same.none { it.id != one.id }) return one.label
    return "${one.label} (${one.apart(same) ?: (same.indexOfFirst { it.id == one.id } + 1)})"
}

/** Its name above a line with its [detail], which often tells hosts with the same name apart already. */
fun List<HostView>.nameAbove(host: Host, detail: (Host) -> String): String {
    val one = first(host)
    val same = namesakes(one)
    val told = one.apart(same) != null && same.none { it.id != one.id && detail(of(it.id)?.host ?: it) == detail(host) }
    return if (told) one.label else nameOf(host)
}

/** The computers with the name of [one], itself among them. */
private fun List<HostView>.namesakes(one: Host) = distinctBy { it.group }.map { first(it.host) }.filter { it.label == one.label }

/** What only this one of the hosts with its name has. Null: nothing short, so they are numbered. */
private fun Host.apart(same: List<Host>): String? = listOf<(Host) -> String?>(
    { if (it.way != Way.TAILSCALE) "SSH" else if (it.onTailnet) "Tailscale" else "Nearby" },
    { h -> h.user.takeIf { h.way != Way.TAILSCALE && it.isNotBlank() } },
    { h -> "port ${h.port}".takeIf { h.way != Way.TAILSCALE } },
).firstNotNullOfOrNull { of -> of(this)?.takeIf { mine -> same.none { it.id != id && of(it) == mine } } }

val Host.route get() = if (way == Way.TAILSCALE) address else "$user@$address" + if (port.toInt() == 22) "" else ":$port"

/** The host that [host] is reached through. */
fun List<HostView>.through(host: Host): String? = host.jump?.let { id -> find { it.host.id == id } }?.let { nameOf(it.host) }

/** For a line in a list, where a long name in Tailscale has no room. */
fun List<HostView>.wayTo(host: Host): String = when {
    host.way != Way.TAILSCALE -> through(host)?.let { "Through $it" } ?: host.route
    host.name.isBlank() -> host.route
    else -> host.pairedWay(find { it.host.id == host.id }?.near == true)
}

/** What a connection to a host with several is called. Its address says the rest. */
fun List<HostView>.wayName(way: HostView): String =
    if (way.host.way == Way.TAILSCALE) way.host.pairedWay(way.near) else through(way.host)?.let { "SSH through $it" } ?: "SSH"

/** How a paired host is reached. [near]: it was in the same network just now. */
fun Host.pairedWay(near: Boolean): String = if (near || !onTailnet) "In the same network" else "Over Tailscale"

val Host.onTailnet get() = tailnet?.run { dns.isNotEmpty() || address.isNotEmpty() } ?: true
val Host.onLan get() = !tailnet?.lan.isNullOrEmpty()

/** A connection's state in a few words. */
fun HostView.words(): String = when (val phase = phase) {
    Phase.Idle -> "Not connected"
    Phase.Connecting -> "Connecting"
    Phase.Connected -> "Connected"
    is Phase.Reconnecting -> if (tailscaleOff) "Tailscale is off" else "Reconnecting"
    is Phase.NeedsUser -> "Needs you to sign in"
    is Phase.Failed -> when (phase.kind) {
        FailureKind.HOST_KEY_CHANGED -> "Its key has changed"
        FailureKind.HOST_KEY_UNEXPECTED -> "Not the key its code said"
        FailureKind.DENIED -> "Sign-in refused"
        FailureKind.TAILSCALE -> "Tailscale is off"
        FailureKind.NOT_PAIRED -> "Not paired anymore"
        else -> "Couldn't connect"
    }
    is Phase.NeedsDaemon -> "Needs goattyd"
    is Phase.Installing -> "Installing goattyd"
}

/** Something is going on that ends by itself. */
val HostView.busy get() = phase == Phase.Connecting || (phase is Phase.Reconnecting && !tailscaleOff) || phase is Phase.Installing

fun HostView.icon() = when (os) {
    "macos" -> R.drawable.ic_command
    "linux" -> R.drawable.ic_linux
    else -> R.drawable.ic_monitor
}

fun InstallStep.words() = when (this) {
    InstallStep.HOST_DOWNLOAD -> "The host downloads goattyd"
    InstallStep.PHONE_DOWNLOAD -> "Downloading goattyd"
    InstallStep.UPLOAD -> "Copying goattyd to the host"
    InstallStep.START -> "Starting goattyd"
}

@Composable
fun HostView.color(): Color = when (phase) {
    Phase.Connected -> goatty.success.c
    Phase.Connecting, is Phase.Reconnecting, is Phase.Installing -> goatty.warning.c
    is Phase.Failed -> goatty.danger.c
    is Phase.NeedsUser, is Phase.NeedsDaemon -> goatty.warning.c
    Phase.Idle -> goatty.faint.c
}

@Composable
fun PaneView.color(): Color = when {
    link is PaneLink.Lost || link is PaneLink.Exited -> goatty.faint.c
    link != PaneLink.Connected -> goatty.warning.c
    report?.state == ProgramState.BLOCKED -> goatty.warning.c
    report?.state == ProgramState.ERROR -> goatty.danger.c
    report?.state == ProgramState.WORKING -> goatty.accent.c
    else -> goatty.success.c
}

/** A path with the home directory as `~`, short enough for one line. */
fun shortPath(path: String): String =
    path.replaceFirst(Regex("^(/home/[^/]+|/Users/[^/]+|/root)(?=/|$)"), "~")

fun SessionView.name(): String = nameOf(title, process, cwd)

/** In the app's language, not the phone's: `1.3 MB`. */
fun size(bytes: ULong): String {
    val units = listOf("B", "kB", "MB", "GB", "TB")
    var n = bytes.toDouble()
    var unit = 0
    while (n >= 999.5 && unit < units.lastIndex) {
        n /= 1000
        unit++
    }
    return (if (unit == 0 || n >= 99.95) "%.0f" else "%.1f").format(java.util.Locale.ROOT, n).removeSuffix(".0") + " ${units[unit]}"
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
