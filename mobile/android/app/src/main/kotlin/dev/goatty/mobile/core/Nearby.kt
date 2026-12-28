package dev.goatty.mobile.core

import android.content.Context
import android.net.ConnectivityManager
import android.net.InetAddresses
import android.net.LinkAddress
import android.net.NetworkCapabilities
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Build
import android.util.Log
import java.net.Inet4Address
import java.net.InetAddress
import java.net.NetworkInterface
import java.util.concurrent.Executor
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.flow.channelFlow
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/** What computers with goatty call themselves in a network (DNS-SD). */
private const val SERVICE = "_goatty._tcp"

/** The computers with goatty around the phone. */
data class Around(
    /** The phone is in a network that can have some. */
    val network: Boolean = true,
    /** Whoever is there had the time to answer. */
    val sure: Boolean = false,
    val found: List<Nearby> = emptyList(),
)

/** Looks around for as long as it's collected. */
fun Core.around(): Flow<Around> = channelFlow {
    val heard = MutableStateFlow(emptyList<Advert>())
    launch { context.adverts().collect { heard.value = it } }
    val start = System.nanoTime()
    while (true) {
        val asked = heard.value
        val found = if (asked.isEmpty()) emptyList() else app.lookNearby(asked)
        send(Around(context.isInNetwork(), System.nanoTime() - start > 4_000_000_000, found))
        // Pairing opens and closes there without another word.
        withTimeoutOrNull(3_000) { heard.first { it != asked } }
    }
}.flowOn(Dispatchers.IO)

/** What's said in the networks the phone is in. Nothing is asked of anyone yet. */
private fun Context.adverts(): Flow<List<Advert>> = callbackFlow {
    val manager = getSystemService(NsdManager::class.java)
    val known = LinkedHashMap<String, List<Advert>>()
    val now = Executor { it.run() }

    @Synchronized
    fun set(name: String, adverts: List<Advert>?) {
        if (adverts == null) known.remove(name) else known[name] = adverts
        trySend(known.values.flatten())
    }

    val watched = HashMap<String, NsdManager.ServiceInfoCallback>()
    // Before Android 14 only one can be asked for at a time.
    val waiting = ArrayDeque<NsdServiceInfo>()
    var asking = false

    fun askNext() {
        val next = synchronized(waiting) {
            if (asking) return
            waiting.removeFirstOrNull()?.also { asking = true } ?: return
        }
        fun over() {
            synchronized(waiting) { asking = false }
            askNext()
        }
        @Suppress("DEPRECATION")
        manager.resolveService(next, object : NsdManager.ResolveListener {
            override fun onServiceResolved(info: NsdServiceInfo) {
                set(info.serviceName, info.adverts())
                over()
            }

            override fun onResolveFailed(info: NsdServiceInfo, error: Int) = over()
        })
    }

    val listener = object : NsdManager.DiscoveryListener {
        override fun onDiscoveryStarted(type: String) {}
        override fun onDiscoveryStopped(type: String) {}
        override fun onStopDiscoveryFailed(type: String, error: Int) {}

        override fun onStartDiscoveryFailed(type: String, error: Int) {
            Log.w("goatty", "looking for computers failed: $error")
        }

        override fun onServiceFound(info: NsdServiceInfo) {
            if (Build.VERSION.SDK_INT < 34) {
                synchronized(waiting) { waiting.addLast(info) }
                return askNext()
            }
            val callback = object : NsdManager.ServiceInfoCallback {
                override fun onServiceInfoCallbackRegistrationFailed(error: Int) {}
                override fun onServiceInfoCallbackUnregistered() {}
                override fun onServiceLost() = set(info.serviceName, null)
                override fun onServiceUpdated(now: NsdServiceInfo) = set(info.serviceName, now.adverts())
            }
            if (synchronized(watched) { watched.putIfAbsent(info.serviceName, callback) } == null) manager.registerServiceInfoCallback(info, now, callback)
        }

        override fun onServiceLost(info: NsdServiceInfo) {
            if (Build.VERSION.SDK_INT >= 34) synchronized(watched) { watched.remove(info.serviceName) }?.let { runCatching { manager.unregisterServiceInfoCallback(it) } }
            set(info.serviceName, null)
        }
    }
    val on = runCatching { manager.discoverServices(SERVICE, NsdManager.PROTOCOL_DNS_SD, listener) }.onFailure { Log.w("goatty", it) }.isSuccess
    awaitClose {
        if (on) runCatching { manager.stopServiceDiscovery(listener) }
        if (Build.VERSION.SDK_INT >= 34) for (c in synchronized(watched) { watched.values.toList() }) runCatching { manager.unregisterServiceInfoCallback(c) }
    }
}.conflate()

private fun NsdServiceInfo.adverts(): List<Advert> {
    val key = attributes["k"]?.toString(Charsets.US_ASCII) ?: return emptyList()
    @Suppress("DEPRECATION")
    val addresses = if (Build.VERSION.SDK_INT >= 34) hostAddresses else listOfNotNull(host)
    return addresses.filterIsInstance<Inet4Address>().mapNotNull { a -> a.hostAddress?.let { Advert(it, port.toUShort(), key) } }
}

// ---- the way there ----

/**
 * The network that [address], a private one, belongs to. 0: the system knows
 * the way, the phone's own hotspot for example. Null: it's somewhere else.
 * goatty encrypts there, so a wrong guess gives nothing away.
 */
fun Context.lanWay(address: String): ULong? {
    val to = runCatching { InetAddresses.parseNumericAddress(address) }.getOrNull() ?: return null
    val manager = getSystemService(ConnectivityManager::class.java)
    for ((network, addresses) in manager.locals()) if (addresses.any { to.isIn(it.address, it.prefixLength) }) return network.networkHandle.toULong()
    if (ownNetworks().any { (at, length) -> to.isIn(at, length) }) return 0uL
    // A VPN into the network at home.
    @Suppress("DEPRECATION")
    val vpns = manager.allNetworks.filter { manager.getNetworkCapabilities(it)?.hasTransport(NetworkCapabilities.TRANSPORT_VPN) == true }
    val leads = vpns.any { v -> manager.getLinkProperties(v)?.routes.orEmpty().any { it.destination.prefixLength >= 8 && runCatching { it.matches(to) }.getOrDefault(false) } }
    return if (leads) 0uL else null
}

/** Whether other computers can be around: over Wi-Fi, a cable or the phone's own hotspot. */
fun Context.isInNetwork(): Boolean = getSystemService(ConnectivityManager::class.java).locals().any { it.second.isNotEmpty() } || ownNetworks().isNotEmpty()

@Suppress("DEPRECATION") // As in tailnetWay.
private fun ConnectivityManager.locals() = allNetworks.mapNotNull { network ->
    val can = getNetworkCapabilities(network) ?: return@mapNotNull null
    val local = can.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) || can.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)
    if (!local || can.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) null else network to getLinkProperties(network)?.linkAddresses.orEmpty().filter(LinkAddress::isV4)
}

private val LinkAddress.isV4 get() = address is Inet4Address

/** Android doesn't call its hotspot a network. */
private fun ownNetworks(): List<Pair<InetAddress, Int>> = runCatching {
    NetworkInterface.getNetworkInterfaces().toList().filter { it.isUp && !it.isLoopback && !it.isPointToPoint && HOTSPOTS.any(it.name::startsWith) }
        .flatMap { it.interfaceAddresses }.filter { it.address is Inet4Address }.map { it.address to it.networkPrefixLength.toInt() }
}.getOrDefault(emptyList())

/** What the interfaces of a hotspot, over Wi-Fi, USB or Bluetooth, are called. */
private val HOTSPOTS = listOf("ap", "swlan", "softap", "wlan1", "wlan2", "rndis", "usb", "ncm", "bt-pan")

internal fun InetAddress.isIn(network: InetAddress, length: Int): Boolean {
    val (a, b) = address to network.address
    if (a.size != b.size || length !in 1..a.size * 8) return false
    return (0 until length).all { i -> (a[i / 8].toInt() xor b[i / 8].toInt()) shr (7 - i % 8) and 1 == 0 }
}

/** Finds saved hosts again that have another address by now, while one isn't reached. */
suspend fun Core.findLost() {
    while (true) {
        withTimeoutOrNull(15_000) { around().collect {} }
        delay(60_000)
    }
}

/** It was in the phone's network once, and isn't reached. */
val HostView.isLost: Boolean
    get() = !host.tailnet?.lan.isNullOrEmpty() && when (val p = phase) {
        is Phase.Reconnecting -> true
        is Phase.Failed -> p.kind == FailureKind.NETWORK || p.kind == FailureKind.TAILSCALE
        else -> false
    }
