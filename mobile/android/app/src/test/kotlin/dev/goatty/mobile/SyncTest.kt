package dev.goatty.mobile

import android.app.Application
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.unit.dp
import com.github.takahirom.roborazzi.ExperimentalRoborazziApi
import com.github.takahirom.roborazzi.captureScreenRoboImage
import dev.goatty.mobile.core.App
import dev.goatty.mobile.core.AppConfig
import dev.goatty.mobile.core.ConflictSide
import dev.goatty.mobile.core.Host
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.LoginWay
import dev.goatty.mobile.core.NewDevice
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.PluginToReview
import dev.goatty.mobile.core.Reach
import dev.goatty.mobile.core.SharedValue
import dev.goatty.mobile.core.Standing
import dev.goatty.mobile.core.SyncConflict
import dev.goatty.mobile.core.SyncHost
import dev.goatty.mobile.core.SyncOffer
import dev.goatty.mobile.core.SyncView
import dev.goatty.mobile.core.TrustReview
import dev.goatty.mobile.core.TrustedChange
import dev.goatty.mobile.core.TrustedDevice
import dev.goatty.mobile.core.Way
import dev.goatty.mobile.ui.GoattyTheme
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.settings.SettingsHub
import dev.goatty.mobile.ui.settings.ShellPage
import dev.goatty.mobile.ui.setup.Apart
import dev.goatty.mobile.ui.setup.Differences
import dev.goatty.mobile.ui.setup.HostChoice
import dev.goatty.mobile.ui.setup.SyncActions
import dev.goatty.mobile.ui.setup.SyncHostPage
import dev.goatty.mobile.ui.setup.SyncPage
import dev.goatty.mobile.ui.setup.TrustPage
import dev.goatty.mobile.ui.setup.news
import java.nio.file.Files
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.ParameterizedRobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** The settings that hosts share, with made-up hosts. Pictures land in `build/screens/sync`. */
@OptIn(ExperimentalRoborazziApi::class)
@RunWith(ParameterizedRobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], application = Application::class)
class SyncTest(private val name: String, qualifiers: String, private val scale: Float) {
    init {
        RuntimeEnvironment.setQualifiers(qualifiers)
        RuntimeEnvironment.setFontScale(scale)
    }

    @get:Rule val compose = createAndroidComposeRule<ComponentActivity>()

    companion object {
        @JvmStatic
        @ParameterizedRobolectricTestRunner.Parameters(name = "{0}")
        fun sizes() = listOf<Array<Any>>(arrayOf("phone", "w411dp-h891dp-420dpi", 1f), arrayOf("small", "w320dp-h640dp-320dpi", 1.3f))
    }

    private lateinit var app: App

    @Before
    fun start() {
        app = App(AppConfig(Files.createTempDirectory("core").toString(), "Test phone"), QuietPlatform)
    }

    private fun shoot(what: String) {
        compose.waitForIdle()
        captureScreenRoboImage("build/screens/sync/$name-$what.png")
    }

    private fun show(what: String, title: String = "Sync", light: Boolean = false, content: @Composable () -> Unit) {
        val colors = if (light) app.run { setSettings(settings().copy(theme = themes().first { !it.dark }.id)); colors() } else app.colors()
        compose.setContent { GoattyTheme(colors) { Surface(color = goatty.bg.c) { Page(title, {}) { Column(Modifier.padding(0.dp), Arrangement.spacedBy(12.dp)) { content() } } } } }
        shoot(what)
    }

    private val now get() = (System.currentTimeMillis() / 1000).toULong()

    private fun host(name: String, standing: Standing = Standing.SYNCED, follows: Boolean = standing == Standing.SYNCED || standing == Standing.WAITING, connected: Boolean = true, own: List<SharedValue> = emptyList(), local: List<SharedValue> = emptyList(), reviews: List<PluginToReview> = emptyList(), problem: String? = null) =
        SyncHost(name + "0123456789", name, name, standing, follows, connected, false, now - 130uL, problem, own, local, reviews)

    private fun view(vararg hosts: SyncHost, on: Boolean = true, offers: List<SyncOffer> = emptyList(), conflicts: List<SyncConflict> = emptyList(), devices: List<NewDevice> = emptyList()) =
        SyncView(on, false, offers, hosts.toList(), conflicts, devices, if (on) listOf(TrustedDevice("cfe004cb99", "My phone", true), TrustedDevice("0908f82f11", "laptop", false)) else emptyList())

    private val prompt = SharedValue("prompt.two_line", "Prompt: two line", "On", "Off")

    private val conflicts get() = listOf(
        SyncConflict("set/aliases.gs", "Alias gs", null, listOf(ConflictSide("a", "This phone", "git status", now - 7200uL), ConflictSide("b", "laptop", "git status -sb", now - 9000uL))),
        SyncConflict("host/x/history.size", "History: commands to keep", "pi", listOf(ConflictSide("a", "This phone", "5,000", now - 7200uL), ConflictSide("b", "laptop", "100,000", now - 9000uL))),
    )

    @Test fun offered() {
        var joined = ""
        show("offer") { SyncPage(view(host("devbox", Standing.ELSEWHERE), host("pi", Standing.ELSEWHERE), on = false, offers = listOf(SyncOffer("d", listOf("devbox", "pi"), listOf("laptop")))), on = SyncActions(join = { joined = it.device })) }
        compose.onNodeWithText("Join").performScrollTo().performClick()
        assertEquals("d", joined)
    }

    @Test fun started() {
        var from = ""
        show("start") { SyncPage(view(host("devbox", Standing.UNDECIDED), host("pi", Standing.UNDECIDED), host("nas", Standing.AWAY, connected = false), on = false), preferred = "pi", on = SyncActions(start = { from = it.name })) }
        compose.onNodeWithText("devbox").performScrollTo().performClick()
        compose.onNodeWithText("Start with devbox").performScrollTo().performClick()
        assertEquals("devbox", from)
    }

    @Test fun notConnected() = show("start-none") { SyncPage(view(host("nas", Standing.AWAY, connected = false), on = false)) }

    @Test fun upToDate() {
        var turned = ""
        show("fine") {
            SyncPage(view(host("devbox"), host("pi", own = listOf(prompt)), host("nas", Standing.WAITING, connected = false), host("work", Standing.SEPARATE), host("old", Standing.TOO_OLD)), on = SyncActions(turn = { h, on -> turned = "${h.name} $on" }))
        }
        compose.onNodeWithContentDescription("Share settings with old").performScrollTo().assertIsNotEnabled()
        compose.onNodeWithContentDescription("Share settings with work").performScrollTo().performClick()
        assertEquals("work true", turned)
    }

    /** Somebody who never opens the page hears of it in the settings. */
    @Test fun newsInTheSettings() {
        assertEquals(null, view(on = false).news())
        assertEquals("2 hosts share one setup" to false, view(host("a"), host("b")).news())
        val news = view(host("a"), host("b", local = listOf(prompt)), conflicts = conflicts, devices = listOf(NewDevice("m", "Old phone", 1u, true))).news()
        assertEquals("3 things wait for you" to true, news)
        compose.setContent { GoattyTheme(app.colors()) { Surface(color = goatty.bg.c) { SettingsHub(sync = news) } } }
        compose.onNodeWithText("3 things wait for you").performScrollTo()
        shoot("settings")
    }

    @Test fun light() = show("fine-light", light = true) { SyncPage(view(host("devbox"), host("pi", own = listOf(prompt)))) }

    @Test fun muchToDecide() {
        val settled = mutableListOf<Pair<String?, String>>()
        show("busy") {
            SyncPage(
                view(
                    host("devbox", local = listOf(SharedValue("aliases.k", "Alias k", "kubectl", "Not set"))), host("pi", reviews = listOf(PluginToReview("docker", "It asks for more than you allowed."))),
                    conflicts = conflicts, devices = listOf(NewDevice("l", "laptop", 4u, false), NewDevice("m", "Old phone", 1u, true)),
                ),
                on = SyncActions(settle = { key, device -> settled += key to device }),
            )
        }
        compose.onNodeWithText("Alias gs").performScrollTo().performClick()
        shoot("conflict")
        compose.onNode(hasText("git status -sb") and hasText("laptop", substring = true) and !hasText("laptop:", substring = true)).performClick()
        compose.waitForIdle()
        assertEquals(listOf<Pair<String?, String>>("set/aliases.gs" to "b"), settled)
    }

    /** What happens to either value is said before it's chosen. */
    @Test fun changedOnTheHost() {
        var share: Boolean? = null
        val own = SharedValue("history.size", "History: commands to keep", "5,000", "100,000")
        show("local") { SyncPage(view(host("devbox"), host("nas", own = listOf(own)), host("pi", local = listOf(SharedValue("history.size", "History: commands to keep", "20,000", "100,000")))), on = SyncActions(local = { _, all -> share = all })) }
        compose.onNodeWithText("Changed on pi itself").performScrollTo().performClick()
        shoot("local-open")
        compose.onNodeWithText("They change from 100,000 to 20,000\nBut not nas, with its own value").assertExists()
        compose.onNodeWithText("Keep it on pi only").performClick()
        compose.waitForIdle()
        assertEquals(false, share)
    }

    @Test fun oneHost() {
        var dropped = ""
        show("host", "pi") { SyncHostPage(host("pi", own = listOf(prompt, SharedValue("aliases.k", "Alias k", "kubectl --context home", "kubectl"))), true, onDrop = { dropped = it.name }) }
        compose.onNodeWithContentDescription("More for Alias k").performClick()
        shoot("host-menu")
        compose.onNodeWithText("Use the shared value").performClick()
        assertEquals("Alias k", dropped)
    }

    @Test fun oneHostWithTrouble() = show("host-problem", "pi") { SyncHostPage(host("pi", Standing.WAITING, problem = "Couldn't install bat 0.25: no network."), true) }

    @Test fun aNewDevice() {
        var theirs: Boolean? = null
        val changes = listOf(TrustedChange("Alias gs", null, "git status", "git status -sb", true), TrustedChange("Prompt: two line", null, "Not set", "On", false), TrustedChange("History: commands to keep", "pi", "5,000", "100,000", false))
        show("trust", "laptop") { TrustPage(TrustReview("laptop", listOf("Old phone"), listOf("pi"), changes), "3f9a27c4d1", onTrust = { theirs = it }) }
        compose.onNodeWithText("Trust, but keep the current ones").performScrollTo().performClick()
        assertEquals(false, theirs)
    }

    @Test fun aNewDeviceWithTheSame() = show("trust-same", "laptop") { TrustPage(TrustReview("laptop", emptyList(), emptyList(), emptyList()), "3f9a27c4d1") }

    private fun saved(name: String, phase: Phase = Phase.Connected) =
        HostView(Host(name, name, "$name.home", 22u, "me", "k", null, false, null, 20uL, way = Way.GOATTYD), phase, name, "linux", "0.4.6", false, 38u, LoginWay.PASSWORD, emptyList(), 1uL, color = 0xff88c0d0u)

    /** Whom a change reaches is said at the top, and can be changed there. */
    @Test fun whomAChangeReaches() {
        val hosts = listOf(saved("devbox"), saved("pi"), saved("work"))
        val sharing = listOf(host("devbox"), host("pi"))
        fun setup(id: String, reach: Reach, own: UInt = 0u) = app.setup(id).copy(hostId = id, reach = reach, own = own)
        var picked: Pair<Boolean, String>? = null
        show("reach", "History") {
            HostChoice(hosts[1], hosts, setup("pi", Reach.All(2u)), sharing) { all, id -> picked = all to id }
            HostChoice(hosts[1], hosts, setup("pi", Reach.Here, 3u), sharing) { _, _ -> }
            HostChoice(hosts[2], hosts, setup("work", Reach.Own), sharing) { _, _ -> }
            Apart("work")
            Differences(setup("pi", Reach.All(2u)), listOf(host("devbox"), host("pi", own = listOf(SharedValue("history.size", "History: commands to keep", "5,000", "100,000"), prompt))), listOf("history."))
        }
        compose.onNodeWithText("On all synced hosts").performClick()
        shoot("reach-open")
        compose.onNodeWithText("devbox only").performClick()
        compose.waitForIdle()
        assertEquals(false to "devbox", picked)
    }

    @Test fun whatNoHostShares() {
        for (windows in listOf(false, true)) for (p in ShellPage.entries) {
            val (plain, split) = p.sections(windows).flatMap { it.settings }.map { it.title } to p.sections(windows, "pi")
            assertEquals("nothing is lost", plain.sorted(), split.flatMap { it.settings }.map { it.title }.sorted())
        }
        val titles = listOf(false, true).flatMap { w -> ShellPage.entries.flatMap { p -> p.sections(w).flatMap { it.settings } } }.map { it.title }
        assertEquals("they're still called that", emptySet<String>(), ShellPage.ONE_COMPUTER - titles.toSet())
    }
}
