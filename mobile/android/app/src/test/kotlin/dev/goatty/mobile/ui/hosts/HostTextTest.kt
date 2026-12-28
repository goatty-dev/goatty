package dev.goatty.mobile.ui.hosts

import dev.goatty.mobile.core.Host
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.Way
import org.junit.Assert.assertEquals
import org.junit.Test

class HostTextTest {
    private fun host(id: String, name: String, address: String, port: Int = 22) = Host(id, name, address, port.toUShort(), "me", null, null, false, null, 0uL, way = Way.GOATTYD)

    @Test
    fun equalNamesAreToldApart() {
        val hosts = listOf(host("1", "", "10.0.0.1"), host("2", "", "10.0.0.1", 2200), host("3", "box", "a"), host("4", "box", "b"), host("5", "nas", "c"))
        val views = hosts.map { HostView(it, Phase.Idle, null, null, null, false, null, null, emptyList(), null) }
        assertEquals(listOf("10.0.0.1 (port 22)", "10.0.0.1 (port 2200)", "box (1)", "box (2)", "nas"), hosts.map(views::nameOf))
    }

    @Test
    fun oneComputerIsThereOnce() {
        val paired = Host("2", "", "box.tail1.ts.net", 22u, "", null, null, false, null, 9uL, way = Way.TAILSCALE)
        fun view(host: Host, phase: Phase, computer: String, front: Boolean) = HostView(host, phase, null, null, null, false, null, null, emptyList(), null, computer = computer, front = front)
        val views = listOf(
            view(host("1", "box", "10.0.0.1").copy(lastUsed = 5uL), Phase.Idle, "1", false),
            view(host("3", "nas", "c"), Phase.Connected, "3", true),
            view(paired, Phase.Connected, "1", true),
        )
        assertEquals("in the place of the first, as the one in use", listOf("2", "3"), views.computers().map { it.host.id })
        assertEquals("2", views.of("1")?.host?.id)
        assertEquals(null, views.of("9"))
        assertEquals("the same name, whichever is in use", listOf("box", "box"), listOf("1", "2").map { views.nameOf(views.of(it)!!.host) })
        assertEquals("1", views.computerOf("2"))
        assertEquals(9uL, views.lastUsed(views[0]))
        assertEquals(listOf("SSH", "Over Tailscale"), views.ways("2").map(views::wayName))
        // Another computer with that name still has to be told apart.
        val two = views + view(host("4", "box", "d", 2200), Phase.Idle, "4", true)
        assertEquals(listOf("box (port 22)", "box (port 2200)"), listOf("2", "4").map { two.nameOf(two.of(it)!!.host) })
    }
}
