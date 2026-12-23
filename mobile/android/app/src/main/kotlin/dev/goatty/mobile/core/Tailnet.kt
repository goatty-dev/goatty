package dev.goatty.mobile.core

import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.net.InetAddresses
import android.net.LinkProperties
import android.net.NetworkCapabilities
import android.net.RouteInfo
import android.net.Uri
import android.os.Build
import java.net.InetAddress

/** The Tailscale app. */
const val TAILSCALE = "com.tailscale.ipn"

/**
 * How [address] is reached through the tunnel of the phone's VPN. An address
 * that looks right proves nothing: cellular networks use 100.64.0.0/10 too,
 * and so do other VPNs. Only Tailscale gives out its IPv6 addresses. Where
 * IPv6 is off there, a route to other computers of a tailnet has to do.
 */
fun Context.tailnetWay(address: String): TailnetWay {
    val to = runCatching { InetAddresses.parseNumericAddress(address) }.getOrNull() ?: return TailnetWay.Elsewhere
    val manager = getSystemService(ConnectivityManager::class.java)
    var on = false
    @Suppress("DEPRECATION") // Asking for networks with a callback has no answer yet the moment it's needed.
    for (network in manager.allNetworks) {
        if (manager.getNetworkCapabilities(network)?.hasTransport(NetworkCapabilities.TRANSPORT_VPN) != true) continue
        val link = manager.getLinkProperties(network) ?: continue
        val sure = link.linkAddresses.any { it.address.address.size == 16 && isTailnet(it.address.address) }
        if (!sure && link.routes.none { link.isPeers(it) }) continue
        on = true
        if (link.leadsTo(to, sure)) return TailnetWay.Through(network.networkHandle.toULong())
    }
    return if (on) TailnetWay.Elsewhere else TailnetWay.Off
}

private fun LinkProperties.leadsTo(to: InetAddress, sure: Boolean): Boolean {
    val best = routes.filter { runCatching { it.matches(to) }.getOrDefault(false) }.maxByOrNull { it.destination.prefixLength } ?: return false
    // Android tells since 13 whether a route leads anywhere at all.
    return (sure || isPeers(best)) && (Build.VERSION.SDK_INT < 33 || best.type == RouteInfo.RTN_UNICAST)
}

/** Whether [route] leads to other computers of a tailnet, and nowhere else. */
private fun LinkProperties.isPeers(route: RouteInfo): Boolean {
    val to = route.destination
    return isTailnet(to.address.address) && to.prefixLength >= 10 && linkAddresses.none { it.address == to.address }
}

/** In 100.64.0.0/10 or fd7a:115c:a1e0::/48. */
internal fun isTailnet(ip: ByteArray): Boolean = when (ip.size) {
    4 -> ip[0] == 100.toByte() && (ip[1].toInt() and 0xC0) == 0x40
    16 -> ip.take(6) == listOf(0xfd, 0x7a, 0x11, 0x5c, 0xa1, 0xe0).map { it.toByte() }
    else -> false
}

/** To the Tailscale app, or to where it's found. */
fun Context.openTailscale() {
    val app = packageManager.getLaunchIntentForPackage(TAILSCALE)
    val ways = listOfNotNull(app, Intent(Intent.ACTION_VIEW, Uri.parse("market://details?id=$TAILSCALE")), Intent(Intent.ACTION_VIEW, Uri.parse("https://tailscale.com/download/android")))
    for (way in ways) if (runCatching { startActivity(way.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }.isSuccess) return
}

fun Context.hasTailscale() = packageManager.getLaunchIntentForPackage(TAILSCALE) != null
