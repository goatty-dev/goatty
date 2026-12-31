package dev.goatty.mobile.ui.ways

import android.text.format.DateFormat
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.HostTailscale
import dev.goatty.mobile.core.PairRequest
import dev.goatty.mobile.core.PairedDevice
import dev.goatty.mobile.core.PairingWindow
import dev.goatty.mobile.core.TailscaleState
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.core.Way
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.Code
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.IconTile
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Mono
import dev.goatty.mobile.ui.Notice
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.Pill
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.SwitchItem
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.copy
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.nameOf
import dev.goatty.mobile.ui.hosts.of
import dev.goatty.mobile.ui.keys.Qr
import dev.goatty.mobile.ui.words
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

/** Who may open a host without SSH: over Tailscale, or in its network. */
@Composable
fun HostTailscaleScreen(state: AppState, id: String) {
    val hosts by state.core.hosts.collectAsStateWithLifecycle()
    val view = hosts.of(id)
    val host = view?.host
    if (host == null) {
        LaunchedEffect(Unit) { state.back() }
        return
    }
    val context = LocalContext.current
    val app = state.core.app
    var now by remember { mutableStateOf<HostTailscale?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    // Counts changes: what was asked before one is old news after it.
    var changes by remember { mutableIntStateOf(0) }
    val open = now?.pairing != null
    val owner = LocalLifecycleOwner.current
    // Devices knock while a pairing is open; otherwise little changes by itself.
    LaunchedEffect(id, open) {
        owner.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                val asked = changes
                if (!busy) withContext(Dispatchers.IO) { runCatching { app.hostTailscale(id) } }.onSuccess {
                    if (!busy && changes == asked) now = it
                    error = null
                }.onFailure { if (!busy && changes == asked) error = it.words() }
                delay(if (open) 1_000 else 5_000)
            }
        }
    }
    fun change(work: () -> HostTailscale) {
        busy = true
        changes++
        state.run(work, done = {
            now = it
            busy = false
        }, failed = {
            busy = false
            state.say(it.words())
        })
    }
    HostTailscalePage(
        hosts.nameOf(host), now, error, busy, over = host.way == Way.TAILSCALE, near = view.near,
        TailscaleActions(
            back = { state.back() },
            available = { on -> change { app.setAvailable(id, on) } },
            nearby = { on -> change { app.setNear(id, on) } },
            pairing = { on -> change { app.setPairingOpen(id, on) } },
            decide = { r, yes -> change { app.decidePairing(id, r.id, yes) } },
            share = { d, on -> change { app.letShare(id, d.key, on) } },
            revoke = { d ->
                if (d.thisPhone && host.way == Way.TAILSCALE) {
                    busy = true
                    changes++
                    state.run({ app.unpairThisPhone(id) }, done = {
                        busy = false
                        state.say("Unpaired")
                        state.back()
                    }, failed = {
                        busy = false
                        state.say(it.words())
                    })
                } else change { app.revokeDevice(id, d.key) }
            },
            thisPhone = {
                busy = true
                state.run({ app.pairOverSsh(id).also { state.core.reread(Topic.HOSTS) } }, done = {
                    busy = false
                    state.say("${hosts.nameOf(host)} works without SSH now")
                    state.replace(Screen.NextSteps(it, true))
                }, failed = {
                    busy = false
                    state.say(it.words())
                })
            },
            copy = {
                context.copy(it)
                state.say("Copied")
            },
        ),
    )
}

/** Asks whether [device] may add others. */
private class Sharing(val device: PairedDevice)

class TailscaleActions(
    val back: () -> Unit = {},
    val available: (Boolean) -> Unit = {},
    val nearby: (Boolean) -> Unit = {},
    val pairing: (Boolean) -> Unit = {},
    val decide: (PairRequest, Boolean) -> Unit = { _, _ -> },
    /** Whether a device may add others. */
    val share: (PairedDevice, Boolean) -> Unit = { _, _ -> },
    val revoke: (PairedDevice) -> Unit = {},
    val thisPhone: () -> Unit = {},
    val copy: (String) -> Unit = {},
)

/** What's in the way on the host, in a few words. Null: nothing. */
private fun TailscaleState.trouble(): Pair<String, String>? = when (this) {
    is TailscaleState.Running -> null
    TailscaleState.NotInstalled -> "The host has no Tailscale" to "Install it there from tailscale.com and sign in."
    TailscaleState.NotRunning -> "Tailscale doesn't run there" to "Start it on the host."
    TailscaleState.LoggedOut -> "Tailscale isn't signed in there" to "Run tailscale up on the host."
    TailscaleState.TurnedOff -> "Tailscale is off there" to "Run tailscale up on the host."
    TailscaleState.NeedsApproval -> "The host waits for approval" to "An admin of your Tailscale network has to let it in."
    is TailscaleState.TooOld -> "Tailscale there is too old" to "Version $version doesn't have what goatty needs. Update it on the host."
}

@Composable
fun HostTailscalePage(host: String, now: HostTailscale?, error: String? = null, busy: Boolean = false, over: Boolean = false, near: Boolean = false, act: TailscaleActions = TailscaleActions()) {
    var asking by remember { mutableStateOf<Any?>(null) }
    Page("Pairing with $host", act.back) {
        // Without the host, what's below is neither true nor of any use.
        if (now == null || error != null) {
            if (error != null) Notice(goatty.dangerTone, "That didn't work", error, R.drawable.ic_circle_x) else Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Spinner()
                Body("Asking the host", goatty.muted.c)
            }
            return@Page
        }
        val trouble = now.tailscale.trouble()
        val lan = now.lan
        if (trouble != null && (lan == null || now.on)) Notice(goatty.warningTone, trouble.first, trouble.second, R.drawable.ic_waypoints)
        SectionTitle("Without SSH, for paired devices")
        Group {
            if (lan != null) SwitchItem(
                "In the same network", if (lan.works) "At ${lan.addresses.firstOrNull() ?: "port ${lan.port}"}, always encrypted" else "Same Wi-Fi or cable, always encrypted",
                lan.on, R.drawable.ic_wifi, enabled = !busy,
            ) { on -> if (!on && over && near) asking = "off nearby" else if (!busy) act.nearby(on) }
            SwitchItem(
                "Over Tailscale", (now.tailscale as? TailscaleState.Running)?.let { "From anywhere, as ${it.name}" } ?: trouble?.takeIf { lan != null }?.let { "${it.first}. ${it.second}" } ?: "From anywhere",
                now.on, R.drawable.ic_waypoints, enabled = !busy && (now.on || trouble == null),
            ) { on ->
                if (!on && over && !near) asking = "off" else if (!busy) act.available(on)
            }
        }
        lan?.problem?.let { Notice(goatty.warningTone, "It isn't open to its network", it, R.drawable.ic_wifi) }
        val problem = now.problem
        if (problem != null) {
            Notice(goatty.warningTone, "One more step on the host", problem, R.drawable.ic_terminal)
            now.command?.let {
                Code(it)
                QuietButton("Copy the command", R.drawable.ic_copy) { act.copy(it) }
            }
        }
        val open = now.works || lan?.works == true
        if (open && !over && now.devices.none { it.thisPhone }) {
            Notice(
                goatty.accentTone, "Use it from this phone",
                if (now.works) "Adds a connection over Tailscale. That works from anywhere, without SSH." else "Adds a connection without SSH. That works while both are in the same network.", R.drawable.ic_smartphone,
            ) {
                QuietButton("Pair this phone", R.drawable.ic_link, busy = busy, onClick = act.thisPhone)
            }
        }
        if (open) {
            val pairing = now.pairing
            val me = now.devices.find { it.thisPhone }
            when {
                pairing != null && now.mayShare -> Pairing(pairing, busy, act)
                now.mayShare -> QuietButton("Pair another device", R.drawable.ic_plus, Modifier.fillMaxWidth(), busy = busy) { act.pairing(true) }
                me != null && now.mayAllowItself -> QuietButton("Let this phone add other devices", R.drawable.ic_qr_code, Modifier.fillMaxWidth(), busy = busy) { act.share(me, true) }
                else -> Body("This phone may not add other devices. You can allow it on $host, in its settings under Network.", goatty.muted.c)
            }
        }
        SectionTitle("Paired devices")
        if (now.devices.isEmpty()) Body("None yet.", goatty.muted.c) else Group {
            val dates = DateFormat.getMediumDateFormat(LocalContext.current)
            for (d in now.devices.sortedWith(compareBy({ !it.thisPhone }, { it.paired == 0uL }, { ULong.MAX_VALUE - it.paired }))) {
                // Whether it may add others: from here only with a login, or for this phone.
                val change = now.knowsAccess && !busy && (now.mayAllowOthers || (d.thisPhone && now.mayAllowItself))
                val facts = listOfNotNull(
                    if (d.paired > 0u) "Since ${dates.format(d.paired.toLong() * 1000)}" else null, if (d.thisPhone) null else "key ${d.key.takeLast(6)}",
                    d.sharedBy?.let { "added by $it" }, if (now.knowsAccess && d.mayShare) "may add others" else null,
                )
                Item(
                    d.name, facts.joinToString(", ").replaceFirstChar(Char::uppercase), leading = { IconTile(if (d.thisPhone) R.drawable.ic_smartphone else R.drawable.ic_monitor) },
                    onClick = if (change) { { asking = Sharing(d) } } else null,
                    trailing = {
                        if (d.thisPhone) Pill("This phone", goatty.accentTone)
                        IconAction(R.drawable.ic_trash, "Unpair ${d.name}", enabled = !busy) { asking = d }
                    },
                )
            }
        }
    }
    when (val a = asking) {
        is PairedDevice -> Ask("Unpair ${a.name}?", "Unpair", { asking = null; act.revoke(a) }, { asking = null }, danger = true) {
            Body(if (a.thisPhone) "This phone can't open $host without SSH again until you pair it anew." else "It can't connect again. If it's connected right now, an up to date goattyd on $host ends that too.")
        }
        is Sharing -> {
            val on = !a.device.mayShare
            Ask(if (on) "Let ${a.device.name} add devices?" else "Stop ${a.device.name} from adding devices?", if (on) "Allow" else "Stop", { asking = null; act.share(a.device, on) }, { asking = null }) {
                Body(if (on) "It can then show codes that let others open $host. Do this only for a device you trust." else "Devices it added stay paired. Unpair them here if you don't want them.")
            }
        }
        // This very connection goes over it.
        "off" -> Ask("Stop using Tailscale for $host?", "Turn off", { asking = null; act.available(false) }, { asking = null }, danger = true) {
            Body(if (now?.lan?.works == true) "You are connected over it right now. After that, $host is only reached in its own network." else "You are connected over it right now. To turn it on again, you need the computer itself or SSH.")
        }
        "off nearby" -> Ask("Close $host to its network?", "Turn off", { asking = null; act.nearby(false) }, { asking = null }, danger = true) {
            Body(if (now?.works == true) "You are connected that way right now. After that, $host is only reached over Tailscale." else "You are connected that way right now. To turn it on again, you need the computer itself or SSH.")
        }
    }
}

/** For another device to scan, and those that knock. */
@Composable
private fun Pairing(p: PairingWindow, busy: Boolean, act: TailscaleActions) {
    for (r in p.requests) {
        Digits("Does ${r.name} show the same digits?", r.code, "It wants to pair with this host. If they differ, refuse.", R.drawable.ic_smartphone)
        Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp)) {
            QuietButton("Refuse", R.drawable.ic_x, Modifier.weight(1f), danger = true, enabled = !busy) { act.decide(r, false) }
            PrimaryButton("The same", R.drawable.ic_check, Modifier.weight(1f), enabled = !busy) { act.decide(r, true) }
        }
    }
    val code = p.code
    if (code != null && p.requests.isEmpty()) {
        // It's what the other device needs to see, all of it.
        val whole = remember { BringIntoViewRequester() }
        LaunchedEffect(code) {
            withFrameNanos { }
            whole.bringIntoView()
        }
        SectionTitle("Scan this with the other device")
        Box(Modifier.bringIntoViewRequester(whole)) { Qr(code, "The pairing code as a QR code") }
        p.shortCode?.let { short ->
            Body("In the same network, this is enough:", goatty.muted.c, TextAlign.Center)
            Text(
                short, Modifier.fillMaxWidth().semantics { contentDescription = short.toList().joinToString(" ") }, goatty.text.c, fontFamily = Mono,
                style = MaterialTheme.typography.headlineSmall, textAlign = TextAlign.Center,
            )
        }
        val left = p.secondsLeft.toInt()
        Body("It works once, " + if (left > 60) "for ${(left + 59) / 60} more minutes." else "for less than a minute now.", goatty.muted.c, TextAlign.Center)
    }
    if (p.requests.isEmpty()) Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp)) {
        QuietButton("Stop", R.drawable.ic_x, Modifier.weight(1f), enabled = !busy) { act.pairing(false) }
        if (code != null) QuietButton("Copy the code", R.drawable.ic_copy, Modifier.weight(1.4f)) { act.copy(code) }
    }
}
