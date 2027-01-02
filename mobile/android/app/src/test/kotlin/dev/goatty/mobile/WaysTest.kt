package dev.goatty.mobile

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.unit.dp
import com.github.takahirom.roborazzi.ExperimentalRoborazziApi
import com.github.takahirom.roborazzi.captureScreenRoboImage
import com.google.zxing.BarcodeFormat
import com.google.zxing.qrcode.QRCodeWriter
import dev.goatty.mobile.core.App
import dev.goatty.mobile.core.AppConfig
import dev.goatty.mobile.core.Around
import dev.goatty.mobile.core.ChangedKey
import dev.goatty.mobile.core.CoreException
import dev.goatty.mobile.core.DaemonProblem
import dev.goatty.mobile.core.FailureKind
import dev.goatty.mobile.core.FoundCode
import dev.goatty.mobile.core.FoundHost
import dev.goatty.mobile.core.FoundHosts
import dev.goatty.mobile.core.Host
import dev.goatty.mobile.core.HostLan
import dev.goatty.mobile.core.HostTailscale
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.ImportedHostKeys
import dev.goatty.mobile.core.KeyCertificate
import dev.goatty.mobile.core.KeyHome
import dev.goatty.mobile.core.KeyUse
import dev.goatty.mobile.core.KnownHostKey
import dev.goatty.mobile.core.LoginWay
import dev.goatty.mobile.core.Nearby
import dev.goatty.mobile.core.PairRequest
import dev.goatty.mobile.core.PairedDevice
import dev.goatty.mobile.core.PairingWindow
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.Question
import dev.goatty.mobile.core.QuestionField
import dev.goatty.mobile.core.QuestionKind
import dev.goatty.mobile.core.SessionView
import dev.goatty.mobile.core.SharableHost
import dev.goatty.mobile.core.SharedCode
import dev.goatty.mobile.core.SshKey
import dev.goatty.mobile.core.TailnetPeer
import dev.goatty.mobile.core.TailscaleState
import dev.goatty.mobile.core.Way
import dev.goatty.mobile.core.hostIcons
import dev.goatty.mobile.ui.GoattyTheme
import dev.goatty.mobile.ui.LocalWindow
import dev.goatty.mobile.ui.Window
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.FormActions
import dev.goatty.mobile.ui.hosts.HostActions
import dev.goatty.mobile.ui.hosts.HostForm
import dev.goatty.mobile.ui.hosts.HostPage
import dev.goatty.mobile.ui.hosts.HostsPage
import dev.goatty.mobile.ui.hosts.More
import dev.goatty.mobile.ui.hosts.NextStepsPage
import dev.goatty.mobile.ui.hosts.PairedPage
import dev.goatty.mobile.ui.hosts.QuestionDialog
import dev.goatty.mobile.ui.hosts.hostIcon
import dev.goatty.mobile.ui.hosts.nameAbove
import dev.goatty.mobile.ui.hosts.nameOf
import dev.goatty.mobile.ui.hosts.wayName
import dev.goatty.mobile.ui.hosts.wayTo
import dev.goatty.mobile.ui.keys.KeyPage
import dev.goatty.mobile.ui.keys.holdsPrivateKey
import dev.goatty.mobile.ui.ways.AddHostPage
import dev.goatty.mobile.ui.ways.CodeReader
import dev.goatty.mobile.ui.ways.HostTailscalePage
import dev.goatty.mobile.ui.ways.ImportPage
import dev.goatty.mobile.ui.ways.ImportedDialog
import dev.goatty.mobile.ui.ways.KnownHostsPage
import dev.goatty.mobile.ui.ways.PairCode
import dev.goatty.mobile.ui.ways.PairDialog
import dev.goatty.mobile.ui.ways.PairNearbyPage
import dev.goatty.mobile.ui.ways.PairPage
import dev.goatty.mobile.ui.ways.ScanPage
import dev.goatty.mobile.ui.ways.ShareHostsPage
import dev.goatty.mobile.ui.ways.Sight
import dev.goatty.mobile.ui.ways.TailscaleActions
import dev.goatty.mobile.ui.ways.isWholeCode
import dev.goatty.mobile.ui.ways.knownName
import dev.goatty.mobile.ui.ways.namesOfKeys
import java.nio.file.Files
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** The pages for every way to connect: pictures of them, and what their buttons do. */
@OptIn(ExperimentalRoborazziApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-420dpi", application = android.app.Application::class)
class WaysTest {
    @get:Rule val compose = createComposeRule()
    private val app = App(AppConfig(Files.createTempDirectory("core").toString(), "Test phone"), QuietPlatform)

    private fun shoot(name: String, light: Boolean = false, content: @Composable () -> Unit) {
        if (light) app.setSettings(app.settings().copy(theme = app.themes().first { !it.dark }.id))
        val colors = app.colors()
        compose.setContent { GoattyTheme(colors) { Surface(color = goatty.bg.c) { content() } } }
        compose.waitForIdle()
        captureScreenRoboImage("build/screens/ways-$name.png")
    }

    private val box = Host(id = "a", name = "box", address = "box.tail1234.ts.net", user = "", way = Way.TAILSCALE)
    private val plain = Host(id = "b", name = "", address = "192.168.1.20", port = 2222u, user = "admin", way = Way.SHELL)
    private val inner = Host(id = "c", name = "inner", address = "10.0.0.7", user = "me", jump = "b", way = Way.GOATTYD)

    private fun view(host: Host, phase: Phase, off: Boolean = false, at: String? = null) = HostView(
        host, phase, "box", "linux", "0.4.6", false, 38u, LoginWay.KEY, emptyList(), 1uL, tailscaleOff = off, hasTailscale = host.way != Way.SHELL, reachedAt = at,
    )

    private val laptop = Nearby("Laptop", "command", "192.168.1.20", 7422u, "k1", true, null)
    private val desk = Nearby("desk", "server", "192.168.1.21", 7422u, "k2", false, null)
    private val saved = Nearby("box", "house", "192.168.1.22", 7422u, "k3", false, "a")

    @Test fun add() {
        val picked = mutableListOf<Nearby>()
        shoot("add") { AddHostPage(Around(found = listOf(laptop, desk, saved)), { picked += it }) }
        compose.onNodeWithText("Ready to pair").performClick()
        compose.onNodeWithText("You have it already").performClick()
        assertEquals(listOf(laptop, saved), picked)
    }

    @Test fun addLight() = shoot("add-light", light = true) { AddHostPage(Around(found = listOf(laptop))) }
    @Test fun addLooking() = shoot("add-looking") { AddHostPage(Around()) }
    @Test fun addNone() = shoot("add-none") { AddHostPage(Around(sure = true)) }
    @Test fun addWithoutWifi() = shoot("add-no-wifi") { AddHostPage(Around(network = false, sure = true)) }

    @Test fun pairNearby() {
        var pairs = 0
        shoot("nearby") {
            var code by remember { mutableStateOf("") }
            PairNearbyPage(laptop, code, onCode = { code = it }, onPair = { pairs++ })
        }
        compose.onNodeWithText("Pair").assertIsNotEnabled()
        // As it's typed in a hurry.
        compose.onNodeWithText("Code").performTextInput("h7k9 m2pr")
        compose.onNodeWithText("H7K9 M2PR").assertIsDisplayed()
        compose.onNodeWithText("Pair").performClick()
        assertEquals(1, pairs)
    }

    @Test fun pairNearbyClosed() = shoot("nearby-closed") { PairNearbyPage(desk, "H7K9-M2PR", failed = "That isn't the code on the computer. After a few wrong ones it needs a new one.") }

    @Test fun codes() {
        for (whole in listOf("H7K9-M2PR", "h7k9m2pr", " h7k9 m2pr ")) assertTrue(whole, isWholeCode(whole))
        for (part in listOf("", "H7K9-M2P", "H7K9-M2PRX")) assertFalse(part, isWholeCode(part))
    }

    @Test fun scan() = shoot("scan") { ScanPage(Sight.ASKING, "There's no goatty code in this text.") }

    @Test fun scanRefused() {
        var asked = 0
        shoot("scan-refused") { ScanPage(Sight.REFUSED, onAllow = { asked++ }) }
        compose.onNodeWithText("Allow the camera").performClick()
        assertEquals(1, asked)
    }

    @Test fun pair() = shoot("pair") { PairDialog(FoundCode.Pair("box", "box.tail1234.ts.net (100.64.0.9)", false, null, false)) }
    @Test fun pairing() = shoot("pair-busy") { PairDialog(FoundCode.Pair("box", "192.168.1.22", false, null, true), busy = true) }
    @Test fun scannedCodeStartsOnce() {
        val found = FoundCode.Pair("box", "192.168.1.22", false, null, true)
        assertFalse(PairCode("", found).start())
        val scanned = PairCode("", found, now = true)
        assertTrue(scanned.start())
        assertFalse(scanned.start())
    }
    @Test fun pairInPlaceOfAnother() = shoot("pair-replace") { PairDialog(FoundCode.Pair("box", "box.tail1234.ts.net (100.64.0.9)", false, "My box", false)) }

    @Test fun pairWithTailscaleOff() {
        val said = mutableListOf<String>()
        shoot("pair-off") {
            PairDialog(FoundCode.Pair("box", "box.tail1234.ts.net", false, null, false), failed = CoreException.TailscaleOff(null), onTailscale = { said += "tailscale" }, onDismiss = { said += "leave" })
        }
        compose.onNodeWithText("Get Tailscale").performClick()
        compose.onNodeWithText("Cancel").performClick()
        assertEquals(listOf("tailscale", "leave"), said)
    }

    /** The code has both ways, and the phone is in neither network. */
    @Test fun pairWithNoWay() {
        val near = "The phone isn't in the host's own network either."
        shoot("pair-no-way") { PairDialog(FoundCode.Pair("box", "box.tail1234.ts.net", false, null, false, local = true), failed = CoreException.TailscaleOff(near)) }
        compose.onNodeWithText(near, substring = true).assertIsDisplayed()
        compose.onNodeWithText("Allow local network", substring = true).assertDoesNotExist()
    }

    /** Next is Tailscale, and then it goes on by itself: one thing to do. */
    @Test fun digitsWithTailscaleOff() {
        shoot("digits-off") { PairPage("box", null, failed = CoreException.TailscaleOff(null)) }
        compose.onNodeWithText("Continue").assertDoesNotExist()
        compose.onNodeWithText("Try again").assertIsDisplayed()
    }

    private val theKey = "SHA256:uNiVztksCsDhcc0u9e8BrGKvkZ1ptIXTYTa3P1ZXbKs"

    @Test fun jumpHostAsks() = shoot("ask-jump") { QuestionDialog(Question(1uL, "a", "bastion", "ops@bastion.example.org", QuestionKind.HostKey("ssh-ed25519", theKey, false)), "prod-db") { _, _, _ -> } }
    @Test fun lendAKey() = shoot("ask-lend") { QuestionDialog(Question(1uL, "a", "web", "me@web.example.org", QuestionKind.UseKey("Phone", theKey, KeyUse.Login("bob to update packages")))) { _, _, _ -> } }
    @Test fun savedPasswordRefused() = shoot("ask-saved") { QuestionDialog(Question(1uL, "a", "web", "me@web.example.org", QuestionKind.Login("", "", listOf(QuestionField("Password:", false)), false, true, true))) { _, _, _ -> } }

    private fun wrongKey(kind: FailureKind, saved: String?) = view(inner, Phase.Failed("why", kind)).copy(changedKey = ChangedKey("j", "bastion", "192.168.1.20", theKey, saved))
    @Test fun jumpHostChanged() = shoot("host-jump-changed") { HostPage(wrongKey(FailureKind.HOST_KEY_CHANGED, "SHA256:AAAAztksCsDhcc0u9e8BrGKvkZ1ptIXTYTa3P1ZXbKs"), false, HostActions()) }
    @Test fun otherKeyThanTheCode() = shoot("host-unexpected") { HostPage(wrongKey(FailureKind.HOST_KEY_UNEXPECTED, null), false, HostActions()) }

    @Test fun conflictsOnly() = shoot("known-conflicts") { ImportedDialog(ImportedHostKeys(0u, 0u, listOf(KnownHostKey("[a]:2222,b", "ssh-ed25519", theKey)), 0u)) }

    @Test fun digits() {
        val said = mutableListOf<String>()
        shoot("digits") { PairPage("box", "box" to "123 456", onSame = { said += "same" }, onOther = { said += "other" }) }
        // A screen reader says six digits, not two numbers.
        compose.onNodeWithContentDescription("1 2 3   4 5 6").assertIsDisplayed()
        compose.onNodeWithText("The same").performClick()
        compose.onNodeWithText("Different").performClick()
        assertEquals(listOf("same", "other"), said)
    }

    @Test fun digitsWaiting() {
        shoot("digits-waiting") { PairPage("box", "box" to "123 456", busy = true) }
        compose.onNodeWithText("Waiting for the host").assertIsNotEnabled()
        compose.onNodeWithText("Cancel").assertIsDisplayed()
    }

    @Test fun tailscaleOff() = shoot("tailscale-off") { HostPage(view(box, Phase.Reconnecting(""), off = true), false, HostActions()) }

    @Test fun notPaired() {
        var again = 0
        shoot("not-paired") { HostPage(view(box, Phase.Failed("", FailureKind.NOT_PAIRED)), false, HostActions(pairAgain = { again++ })) }
        compose.onNodeWithText("Pair again").performClick()
        assertEquals(1, again)
    }

    @Test fun withoutGoattyd() {
        val ways = mutableListOf<Way>()
        var tmux = 0
        shoot("plain") { HostPage(view(plain, Phase.Connected), false, HostActions(way = { ways += it }, useTmux = { tmux++ })) }
        compose.onNodeWithText("Use tmux").performClick()
        compose.onNodeWithText("Use goattyd").performClick()
        assertEquals(listOf(Way.GOATTYD), ways)
        assertEquals(1, tmux)
    }

    @Test fun severalConnections() {
        val lan = Host(id = "l", name = "box", address = "192.168.1.22", user = "me", way = Way.GOATTYD)
        val ways = listOf(view(lan, Phase.Idle), view(box, Phase.Connected).copy(picked = true))
        val said = mutableListOf<String?>()
        shoot("connections") { HostPage(ways[1], false, HostActions(edit = { said += it }, first = { said += it }), ways = ways.map { it to ways.wayName(it) }) }
        compose.onNodeWithText("In use").assertIsDisplayed()
        compose.onNodeWithText("me@192.168.1.22").performClick()
        compose.onNodeWithText("Try first").performClick()
        compose.onNodeWithText("Automatic").performClick()
        assertEquals(listOf("l", null), said)
    }

    @Test fun sessionsOfAHost() {
        val now = (System.currentTimeMillis() / 1000).toULong()
        val sessions = listOf(3uL to 200uL, 2uL to 9_000uL, 1uL to 200_000uL).map { (id, ago) -> SessionView(id, "", "/home/me", "zsh", 80u, 24u, 0u, now - ago, null) }
        val said = mutableListOf<String>()
        shoot("sessions") { HostPage(view(inner, Phase.Connected).copy(sessions = sessions), false, HostActions(disconnect = { said += "off" }, tailscale = { said += "tailscale" }), through = "bastion") }
        compose.onNodeWithText("3 h ago").assertIsDisplayed()
        for (t in listOf("Pairing and devices", "Disconnect")) {
            compose.onNodeWithContentDescription("More").performClick()
            compose.onNodeWithText(t).performClick()
        }
        assertEquals(listOf("tailscale", "off"), said)
    }

    @Test fun nothingInstalled() {
        val ways = mutableListOf<Way>()
        shoot("install-or-not") {
            HostPage(view(inner, Phase.NeedsDaemon(DaemonProblem.NotInstalled, "Linux x86_64", 21_000_000uL)), false, HostActions(way = { ways += it }))
        }
        compose.onNodeWithText("Use it without goattyd").performClick()
        assertEquals(listOf(Way.SHELL), ways)
    }

    @Test fun details() {
        shoot("details") { HostPage(view(inner, Phase.Connected, at = "10.0.0.8"), false, HostActions(), startWithDetails = true, through = "admin@192.168.1.20:2222") }
        for (t in listOf("Through", "Reached at", "10.0.0.8", "Pairing and devices")) compose.onNodeWithText(t).performScrollTo().assertIsDisplayed()
    }

    @Test fun formWithoutGoattyd() = shoot("form-plain") {
        HostForm(
            null, "192.168.1.20", null, "admin", "2222", "", false, emptyList(), null, false, TextFieldState(), false, true, null, "", FormActions(),
            more = More(kept = false, routes = listOf("nas.example.org:22"), onConnect = "tmux new -A", forwardAgent = true), checked = true,
        )
    }

    @Test fun waysInTheList() {
        val all = listOf(box, plain, inner).map { view(it, Phase.Idle) }
        shoot("hosts") { HostsPage(all) }
        assertEquals("Over Tailscale", all.wayTo(box))
        assertEquals("In the same network", listOf(view(box, Phase.Connected).copy(near = true)).wayTo(box))
        val home = box.copy(address = "192.168.1.20", tailnet = TailnetPeer("", "", "", 0u, "box", "k", 0uL, "192.168.1.20", 7422u, true))
        assertEquals("In the same network", all.wayTo(home))
        assertEquals("Through 192.168.1.20", all.wayTo(inner))
    }

    /** Hosts with the same name are told apart by a word, not by their addresses. */
    @Test fun sameNames() {
        fun names(vararg hosts: Host) = hosts.map { view(it, Phase.Idle) }.let { all -> hosts.map { all.nameOf(it) } to hosts.map { all.nameAbove(it, all::wayTo) } }
        val ssh = Host(id = "s", name = "box", address = "100.64.0.5", port = 22u, user = "me", way = Way.GOATTYD)
        shoot("hosts-same-name") { HostsPage(listOf(ssh, box, inner).map { view(it, Phase.Idle) }) }
        assertEquals(listOf("box (SSH)", "box (Tailscale)", "inner") to listOf("box", "box", "inner"), names(ssh, box, inner))
        assertEquals(listOf("box (me)", "box (root)") to listOf("box", "box"), names(ssh, ssh.copy(id = "r", user = "root")))
        assertEquals(listOf("box (port 22)", "box (port 2222)") to listOf("box", "box"), names(ssh, ssh.copy(id = "p", port = 2222u)))
        // Numbers mean nothing unless the list has them too.
        listOf("box (1)", "box (2)").let { assertEquals(it to it, names(ssh, ssh.copy(id = "o", address = "100.64.0.6"))) }
        listOf("box (1)", "box (2)").let { assertEquals(it to it, names(box, box.copy(id = "o", address = "box-1.tail1234.ts.net"))) }
    }

    /** On its side, pages with and without buttons beside them start at the same edge. */
    @Config(qualifiers = "w891dp-h411dp-land-420dpi")
    @Test fun sideways() = shoot("sideways") {
        CompositionLocalProvider(LocalWindow provides Window(891.dp, 411.dp)) { HostTailscalePage("box", tailscale(PairingWindow(290uL, "goatty-pair:" + "Ab3".repeat(40), emptyList()))) }
    }

    @Config(qualifiers = "w1280dp-h800dp-320dpi")
    @Test fun tablet() = shoot("tablet") {
        CompositionLocalProvider(LocalWindow provides Window(1280.dp, 800.dp)) { AddHostPage(Around(found = listOf(laptop, saved))) }
    }

    private fun tailscale(pairing: PairingWindow? = null, state: TailscaleState = TailscaleState.Running("box.tail1234.ts.net"), here: Boolean = true, lan: HostLan? = null) = HostTailscale(
        state, state is TailscaleState.Running, state is TailscaleState.Running, null, null, 7422u,
        listOf(PairedDevice("k", "Pixel", 1_790_000_000uL, here), PairedDevice("l", "Laptop", 1_780_000_000uL, false)), pairing, lan,
    )

    @Test fun hostTailscale() {
        val gone = mutableListOf<String>()
        shoot("host-tailscale") { HostTailscalePage("box", tailscale(), act = TailscaleActions(revoke = { gone += it.name })) }
        compose.onNodeWithContentDescription("Unpair Laptop").performClick()
        // Never without asking.
        assertEquals(emptyList<String>(), gone)
        compose.onNodeWithText("Unpair").performClick()
        assertEquals(listOf("Laptop"), gone)
    }

    private val lan = HostLan(true, true, null, listOf("192.168.1.20"), 7422u)

    /** A connection isn't cut off without a question. */
    @Test fun hostNearby() {
        val said = mutableListOf<Boolean>()
        shoot("host-nearby") { HostTailscalePage("box", tailscale(state = TailscaleState.NotInstalled, lan = lan), over = true, near = true, act = TailscaleActions(nearby = { said += it })) }
        compose.onNodeWithText("In the same network").performClick()
        assertEquals(emptyList<Boolean>(), said)
        compose.onNodeWithText("Turn off").performClick()
        assertEquals(listOf(false), said)
    }

    @Test fun pairingOpenNearby() = shoot("pairing-open-nearby") { HostTailscalePage("box", tailscale(PairingWindow(290uL, "goatty-pair:" + "Ab3".repeat(40), emptyList(), "H7K9-M2PR"), lan = lan)) }

    @Test fun hostTailscaleMissing() = shoot("host-tailscale-missing") { HostTailscalePage("box", tailscale(state = TailscaleState.NotInstalled)) }

    @Test fun pairingOpen() = shoot("pairing-open") { HostTailscalePage("box", tailscale(PairingWindow(290uL, "goatty-pair:" + "Ab3".repeat(40), emptyList()))) }

    @Test fun pairingAsked() {
        val said = mutableListOf<Boolean>()
        val asks = PairingWindow(200uL, "goatty-pair:Ab3", listOf(PairRequest(1u, "Tablet", "654 321")))
        shoot("pairing-asked") { HostTailscalePage("box", tailscale(asks), act = TailscaleActions(decide = { _, yes -> said += yes })) }
        compose.onNodeWithText("Refuse").performClick()
        compose.onNodeWithText("The same").performClick()
        assertEquals(listOf(false, true), said)
    }

    @Test fun import() = shoot("import") {
        ImportPage(
            FoundHosts(
                listOf(
                    FoundHost("web", "web.example.org", 22u, "me", emptyList(), "~/.ssh/work", null, false, false, false, emptyList()),
                    FoundHost("db", "10.0.0.7", 2222u, null, listOf("web"), null, "tmux new -A", true, true, false, listOf("LocalForward")),
                    FoundHost("old", "192.168.1.20", 22u, "admin", emptyList(), null, null, false, false, true, emptyList()),
                ),
                listOf("~/.ssh/more/*"), 1u,
            ),
            setOf("web", "db"),
        )
    }

    @Test fun hostsThatAreHereAlreadyAreNoChoice() {
        val picked = mutableListOf<String>()
        val here = FoundHost("old", "192.168.1.20", 22u, "admin", emptyList(), null, null, false, false, true, emptyList())
        shoot("import-known") { ImportPage(FoundHosts(listOf(here), emptyList(), 0u), onPick = { name, _ -> picked += name }) }
        compose.onNodeWithText("old").performClick()
        assertEquals(emptyList<String>(), picked)
        compose.onNodeWithText("You already have all of these.").assertIsDisplayed()
    }

    @Test fun knownHosts() {
        shoot("known-hosts") { KnownHostsPage(listOf(KnownHostKey("[box.example.org]:2222", "ssh-ed25519", "SHA256:JBm+7x0nc9C5YsJk9vtoYRZT3mD93CB5Wj4uhT2K0w0"), KnownHostKey("|1|abc=|def=", "ssh-rsa", "SHA256:x")), names = listOf(view(Host(id = "d", name = "My box", address = "Box.example.org", port = 2222u, user = "me", way = Way.GOATTYD), Phase.Idle)).namesOfKeys()) }
        compose.onNodeWithText("My box").assertIsDisplayed()
        assertEquals("box.example.org, port 2222", knownName("[box.example.org]:2222"))
        assertEquals("::1", knownName("::1"))
        assertEquals("Hidden name", knownName("|1|abc=|def="))
    }

    @Test fun certificate() {
        val c = KeyCertificate("ssh-ed25519-cert-v01@openssh.com AAAA", "me at work", listOf("me", "deploy"), 1uL, 1_700_000_000uL, "SHA256:ca")
        shoot("certificate") { KeyPage(SshKey("k", "This phone", "ssh-ed25519", "ssh-ed25519 AAAAC3 phone", "SHA256:abc", KeyHome.VAULT, 1uL, c), emptyList()) }
        compose.onNodeWithText("Expired").performScrollTo().assertIsDisplayed()
    }

    /** A camera's picture of a code: rows with some more bytes at their ends. */
    private fun picture(text: String, stride: Int, turned: Boolean = false, inverted: Boolean = false): ByteArray {
        val code = QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, 400, 400)
        return ByteArray(stride * 480) { i ->
            val (x, y) = i % stride - 120 to i / stride - 40
            val inside = x in 0 until 400 && y in 0 until 400
            val dark = inside && if (turned) code.get(y, 399 - x) else code.get(x, y)
            (if (dark != inverted) 30 else 220).toByte()
        }
    }

    @Test fun readsCodes() {
        val text = "goatty-pair:" + "Ab3_".repeat(30)
        val reader = CodeReader()
        assertEquals(text, reader.read(picture(text, 640), 640, 640, 480))
        assertEquals(text, reader.read(picture(text, 704, turned = true), 704, 640, 480))
        // Light on dark, as in a terminal.
        assertEquals(text, reader.read(picture(text, 640, inverted = true), 640, 640, 480))
        // The last row's padding isn't there on some phones.
        assertEquals(text, reader.read(picture(text, 704).copyOf(704 * 480 - 64), 704, 640, 480))
        assertNull(reader.read(ByteArray(640 * 480) { 120 }, 640, 640, 480))
    }

    @Test fun privateKeysAreRecognized() {
        assertTrue(holdsPrivateKey("-----BEGIN OPENSSH PRIVATE KEY-----\nb3Bl\n-----END OPENSSH PRIVATE KEY-----"))
        assertTrue(holdsPrivateKey("PuTTY-User-Key-File-3: ssh-ed25519\nPrivate-Lines: 1\nAAAA\nPrivate-MAC: 00"))
        assertFalse(holdsPrivateKey("ssh-ed25519 AAAA laptop"))
    }

    private val connected = view(box, Phase.Connected).copy(icon = "server", iconChosen = true, updateAvailable = true)

    @Test fun nextSteps() {
        val said = mutableListOf<Any?>()
        shoot("next-steps") {
            NextStepsPage(connected, "box", true, tailscale().copy(knowsAccess = true, mayShare = false, mayAllowItself = true), onIcon = { said += it }, onColor = { said += it }, onShare = { _, on -> said += on })
        }
        compose.onNodeWithContentDescription("Storage").performClick()
        compose.onNodeWithContentDescription("Red").performClick()
        compose.onNodeWithText("Add other devices from this phone").performScrollTo().performClick()
        compose.onNodeWithText("Use the icon of its system").performScrollTo().performClick()
        assertEquals(listOf("hard-drive", 1.toUByte(), true, null), said)
    }

    @Test fun nextStepsLight() = shoot("next-steps-light", light = true) { NextStepsPage(connected, "box") }

    /** Every icon has a drawing of its own: an unknown name falls back to the monitor. */
    @Test fun everyHostIconIsDrawn() {
        val icons = hostIcons().map { it.name }
        assertEquals(icons.size, icons.map(::hostIcon).toSet().size)
        assertEquals(listOf("monitor"), icons.filter { hostIcon(it) == R.drawable.ic_monitor })
    }

    @Test fun pairedWithSeveral() = shoot("paired-several") { PairedPage(listOf(connected to "box", view(inner, Phase.Connecting) to "inner"), listOf("nas: This code has expired.")) }

    private val sharable = listOf(
        SharableHost("a", "box", "server", 0xff88c0d0u, true, null),
        SharableHost("c", "inner", "laptop", 0xffb48eadu, false, "Allow it on inner, in its settings under Network."),
    )

    @Test fun shareHosts() {
        val chosen = mutableListOf<String>()
        shoot("share") { ShareHostsPage(sharable, setOf("a"), onChoose = { id, _ -> chosen += id }) }
        compose.onNodeWithText("inner").performClick()
        compose.onNodeWithText("box").performClick()
        assertEquals("what may not be shared can't be chosen", listOf("a"), chosen)
    }

    @Test fun shareCode() = shoot("share-code") {
        ShareHostsPage(sharable, setOf("a"), SharedCode(List(3) { "goatty-pair:" + "Ab3".repeat(45) }.joinToString("\n"), listOf("box", "nas", "devbox"), emptyList()))
    }

    /** A phone that may not add devices doesn't get a button that fails. */
    @Test fun noSharingWithoutAccess() {
        shoot("pairing-no-share") { HostTailscalePage("box", tailscale().copy(knowsAccess = true, mayShare = false, mayAllowItself = false)) }
        compose.onNodeWithText("Pair another device").assertDoesNotExist()
    }

    @Test fun allowAnotherToShare() {
        val said = mutableListOf<Pair<String, Boolean>>()
        shoot("pairing-allow") { HostTailscalePage("box", tailscale().copy(knowsAccess = true, mayAllowOthers = true), act = TailscaleActions(share = { d, on -> said += d.name to on })) }
        compose.onNodeWithText("Laptop").performClick()
        assertEquals("it asks first", emptyList<Any>(), said)
        compose.onNodeWithText("Allow").performClick()
        assertEquals(listOf("Laptop" to true), said)
    }
}
