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
}
