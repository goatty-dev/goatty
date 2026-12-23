package dev.goatty.mobile.core

import android.content.Context
import android.net.ConnectivityManager
import android.net.InetAddresses.parseNumericAddress
import android.net.IpPrefix
import android.net.LinkAddress
import android.net.LinkProperties
import android.net.NetworkCapabilities
import android.net.NetworkInfo
import android.net.RouteInfo
import java.net.InetAddress
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowNetwork
import org.robolectric.shadows.ShadowNetworkCapabilities

/** When an address of a tailnet may be spoken to: goatty doesn't encrypt, Tailscale does. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = android.app.Application::class)
class TailnetTest {
    private val context: Context = RuntimeEnvironment.getApplication()
    private val manager = shadowOf(context.getSystemService(ConnectivityManager::class.java))

    @Before fun nothing() = manager.clearAllNetworks()

    private fun prefix(text: String) = text.split('/').let { (a, n) -> parseNumericAddress(a) to n.toInt() }

    // Neither can be made with what Android shows to apps.
    private fun address(text: String) = prefix(text).let { (a, n) ->
        LinkAddress::class.java.getDeclaredConstructor(InetAddress::class.java, Int::class.javaPrimitiveType).apply { isAccessible = true }.newInstance(a, n)
    }

    private fun route(text: String, type: Int) = prefix(text).let { (a, n) ->
        RouteInfo::class.java.getDeclaredConstructor(IpPrefix::class.java, InetAddress::class.java, String::class.java, Int::class.javaPrimitiveType)
            .apply { isAccessible = true }.newInstance(IpPrefix(a, n), null, "tun0", type)
    }

    private fun network(id: Int, transport: Int, addresses: List<String>, routes: List<String>, nowhere: List<String> = emptyList()) {
        val network = ShadowNetwork.newInstance(id)
        @Suppress("DEPRECATION")
        manager.addNetwork(network, null as NetworkInfo?)
        manager.setNetworkCapabilities(network, ShadowNetworkCapabilities.newInstance().also { shadowOf(it).addTransportType(transport) })
        manager.setLinkProperties(network, LinkProperties().apply {
            interfaceName = "tun0"
            setLinkAddresses(addresses.map(::address))
            for (r in routes) addRoute(route(r, RouteInfo.RTN_UNICAST))
            for (r in nowhere) addRoute(route(r, 7 /* RTN_UNREACHABLE */))
        })
    }

    private fun vpn(addresses: List<String>, routes: List<String>, nowhere: List<String> = emptyList()) = network(7, NetworkCapabilities.TRANSPORT_VPN, addresses, routes, nowhere)
    private fun through(address: String) = assertTrue("$address: ${context.tailnetWay(address)}", context.tailnetWay(address) is TailnetWay.Through)

    @Test fun nothingOn() = assertEquals(TailnetWay.Off, context.tailnetWay("100.64.0.9"))

    /** A carrier gives out the same addresses, and routes to them. */
    @Test fun carrier() {
        network(3, NetworkCapabilities.TRANSPORT_CELLULAR, listOf("100.70.1.2/10"), listOf("0.0.0.0/0", "100.64.0.0/10"))
        assertEquals(TailnetWay.Off, context.tailnetWay("100.64.0.9"))
    }

    @Test fun tailscale() {
        vpn(listOf("100.102.1.2/32", "fd7a:115c:a1e0::1/128"), listOf("100.64.0.9/32", "fd7a:115c:a1e0::/48", "100.102.1.2/32"))
        through("100.64.0.9")
        through("fd7a:115c:a1e0::9")
        // On, but this one isn't in it.
        assertEquals(TailnetWay.Elsewhere, context.tailnetWay("100.64.0.10"))
    }

    /** With an exit node everything goes through Tailscale. */
    @Test fun exitNode() {
        vpn(listOf("100.102.1.2/32", "fd7a:115c:a1e0::1/128"), listOf("0.0.0.0/0", "100.102.1.2/32"))
        through("100.64.0.9")
    }

    @Test fun tailscaleWithoutIpv6() {
        vpn(listOf("100.102.1.2/32"), listOf("0.0.0.0/0", "100.64.0.9/32", "100.102.1.2/32"))
        through("100.64.0.9")
        // Only the way to everywhere leads there, and that proves nothing.
        assertEquals(TailnetWay.Elsewhere, context.tailnetWay("100.64.0.10"))
    }

    /** Another VPN whose addresses look the same. */
    @Test fun anotherVpn() {
        vpn(listOf("100.102.1.2/32"), listOf("0.0.0.0/0", "::/0", "100.102.1.2/32"))
        assertEquals(TailnetWay.Off, context.tailnetWay("100.64.0.9"))
        assertEquals(TailnetWay.Off, context.tailnetWay("fd7a:115c:a1e0::9"))
    }

    @Test fun aRouteToNowhere() {
        vpn(listOf("fd7a:115c:a1e0::1/128"), listOf("0.0.0.0/0"), nowhere = listOf("100.64.0.9/32"))
        assertEquals(TailnetWay.Elsewhere, context.tailnetWay("100.64.0.9"))
    }

    @Test fun notAnAddress() = assertEquals(TailnetWay.Elsewhere, context.tailnetWay("box.tail1234.ts.net"))
}
