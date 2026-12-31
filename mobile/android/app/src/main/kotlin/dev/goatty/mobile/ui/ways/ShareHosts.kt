package dev.goatty.mobile.ui.ways

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.SharableHost
import dev.goatty.mobile.core.SharedCode
import dev.goatty.mobile.core.maxSharedHosts
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.Empty
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.Notice
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.SwitchItem
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.copy
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.hostIcon
import dev.goatty.mobile.ui.keys.Qr
import dev.goatty.mobile.ui.words
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** One code that lets a new device into several hosts. */
@Composable
fun ShareHostsScreen(state: AppState) {
    val views by state.core.hosts.collectAsStateWithLifecycle()
    val context = LocalContext.current
    val app = state.core.app
    var hosts by remember { mutableStateOf<List<SharableHost>?>(null) }
    val chosen = remember { mutableStateListOf<String>() }
    var code by remember { mutableStateOf<SharedCode?>(null) }
    var busy by remember { mutableStateOf(false) }
    val connected = views.filter { it.phase == Phase.Connected }.map { it.host.id }.toSet()
    LaunchedEffect(connected) {
        val now = withContext(Dispatchers.IO) { app.sharableHosts() }
        // Those that just came are meant too, until something was left out.
        val before = hosts.orEmpty().filter { it.allowed }.map { it.id }
        val all = chosen.containsAll(before)
        hosts = now
        chosen.retainAll(now.filter { it.allowed }.map { it.id }.toSet())
        if (all) for (h in now) if (h.allowed && h.id !in chosen && chosen.size < maxSharedHosts().toInt()) chosen += h.id
    }
    fun stop() {
        val ids = chosen.toList()
        code = null
        state.run({ app.stopSharing(ids) }, failed = {})
    }
    ShareHostsPage(
        hosts, chosen.toSet(), code, busy,
        onChoose = { id, on -> if (on) chosen += id else chosen -= id },
        onShow = {
            busy = true
            val ids = chosen.toList()
            state.run({ app.shareHosts(ids) }, done = {
                busy = false
                code = it
            }, failed = {
                busy = false
                state.say(it.words())
            })
        },
        onCopy = {
            context.copy(it)
            state.say("Copied")
        },
        onStop = ::stop,
        onBack = {
            if (code != null) stop()
            state.back()
        },
    )
}

@Composable
fun ShareHostsPage(
    hosts: List<SharableHost>?, chosen: Set<String>, code: SharedCode? = null, busy: Boolean = false,
    onChoose: (String, Boolean) -> Unit = { _, _ -> }, onShow: () -> Unit = {}, onCopy: (String) -> Unit = {}, onStop: () -> Unit = {}, onBack: () -> Unit = {},
) {
    val some = hosts.orEmpty().any { it.allowed }
    Page(
        "Add a device", onBack,
        bottom = if (code == null && some) { { PrimaryButton("Show the code", R.drawable.ic_qr_code, Modifier.fillMaxWidth(), enabled = chosen.isNotEmpty(), busy = busy, onClick = onShow) } } else null,
    ) {
        if (code != null) {
            SectionTitle("Scan this with the other device")
            Qr(code.text, "The pairing codes as a QR code")
            Body("Pairs it with ${code.names.joinToString()}.", align = TextAlign.Center)
            Body("Works once, for a few minutes. Show it only to a device you trust.", goatty.muted.c, TextAlign.Center)
            for (f in code.failed) Notice(goatty.warningTone, "One is missing", f, R.drawable.ic_triangle_alert)
            Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp)) {
                QuietButton("Stop", R.drawable.ic_x, Modifier.weight(1f), onClick = onStop)
                QuietButton("Copy the code", R.drawable.ic_copy, Modifier.weight(1.4f)) { onCopy(code.text) }
            }
            return@Page
        }
        if (hosts == null) {
            Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Spinner()
                Body("Asking your hosts", goatty.muted.c)
            }
            return@Page
        }
        if (hosts.isEmpty()) {
            Empty(R.drawable.ic_qr_code, "No host is connected", "Connect to the hosts the new device should open, then come back.")
            return@Page
        }
        Body("Choose what the new phone or computer may open. It then gets one code for all of them.", goatty.muted.c)
        Group {
            for (h in hosts) {
                val on = h.id in chosen
                SwitchItem(h.name, h.note, on, hostIcon(h.icon), enabled = h.allowed && !busy && (on || chosen.size < maxSharedHosts().toInt())) { onChoose(h.id, it) }
            }
        }
        if (chosen.size >= maxSharedHosts().toInt()) Body("One code holds up to ${maxSharedHosts()} hosts.", goatty.muted.c)
    }
}
