package dev.goatty.mobile.ui.ways

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.goatty.mobile.R
import dev.goatty.mobile.core.CoreException
import dev.goatty.mobile.core.FoundCode
import dev.goatty.mobile.core.Pairing
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.core.hasTailscale
import dev.goatty.mobile.core.openTailscale
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.Code
import dev.goatty.mobile.ui.Field
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconTile
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Leads
import dev.goatty.mobile.ui.Mono
import dev.goatty.mobile.ui.Notice
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.PlainText
import dev.goatty.mobile.ui.words

/** The ways a computer gets into the app. */
@Composable
fun AddHostScreen(state: AppState) = AddHostPage(
    onBack = { state.back() }, onScan = { state.go(Screen.Scan) }, onAddress = { state.go(Screen.EditHost(null)) },
    onDigits = { state.go(Screen.Pair) }, onImport = { state.go(Screen.Import) },
)

@Composable
fun AddHostPage(onBack: () -> Unit = {}, onScan: () -> Unit = {}, onAddress: () -> Unit = {}, onDigits: () -> Unit = {}, onImport: () -> Unit = {}) {
    Page("Add a host", onBack) {
        Group {
            Way(R.drawable.ic_scan_qr_code, "Scan a code", "The quickest way, if goatty is on the computer", onScan)
            Way(R.drawable.ic_keyboard, "Enter an address", "Any computer with SSH", onAddress)
        }
        SectionTitle("More ways")
        Group {
            Way(R.drawable.ic_hash, "Compare six digits", "Over Tailscale, without a camera", onDigits)
            Way(R.drawable.ic_laptop, "Import from a computer", "The hosts in its SSH config", onImport)
        }
    }
}

@Composable
private fun Way(icon: Int, title: String, detail: String, onClick: () -> Unit) =
    Item(title, detail, leading = { IconTile(icon) }, onClick = onClick, trailing = { Leads() })

// ---- codes ----

/** A code to pair with, waiting for a yes. */
class PairCode(val text: String, val found: FoundCode.Pair)

/** Do what a scanned, pasted or opened code is for. [unknown]: it isn't one. */
fun AppState.useCode(text: String, unknown: (String) -> Unit = ::say) = run(
    { core.app.readCode(text) },
    done = { found ->
        when (found) {
            is FoundCode.Pair -> code = PairCode(text, found)
            is FoundCode.Ssh -> {
                val known = found.known
                if (known != null) {
                    say("You have this host already.")
                    replace(Screen.Host(known))
                } else {
                    draft = found.host
                    replace(Screen.EditHost(null))
                }
            }
        }
    },
    failed = { unknown(it.words()) },
)

/** Over whatever is on screen: whether to pair with the host of a code. */
@Composable
fun PairQuestion(state: AppState) {
    val code = state.code ?: return
    var busy by remember(code) { mutableStateOf(false) }
    var failed by remember(code) { mutableStateOf<Throwable?>(null) }
    PairDialog(
        code.found, busy, failed,
        onPair = {
            busy = true
            failed = null
            state.run(
                { state.core.app.pairWithCode(code.text).also { state.core.reread(Topic.HOSTS) } },
                // It goes on after the question was put away.
                done = {
                    if (state.code === code) {
                        state.code = null
                        state.replace(Screen.Host(it))
                    } else {
                        state.say("Paired with ${code.found.name}")
                    }
                },
                failed = {
                    busy = false
                    failed = it
                    if (state.code !== code) state.say("Couldn't pair with ${code.found.name}")
                },
            )
        },
        onDismiss = { state.code = null },
    )
}

@Composable
fun PairDialog(found: FoundCode.Pair, busy: Boolean = false, failed: Throwable? = null, onPair: () -> Unit = {}, onDismiss: () -> Unit = {}) {
    val context = LocalContext.current
    val off = failed is CoreException.TailscaleOff
    Ask(
        if (found.replaces != null) "Replace ${found.replaces}?" else if (found.known) "Pair with ${found.name} again?" else "Pair with ${found.name}?",
        if (busy) "Pairing" else if (failed != null) "Try again" else if (found.replaces != null) "Replace" else "Pair", onPair, onDismiss, enabled = !busy, outside = !busy,
        dismiss = if (off) (if (context.hasTailscale()) "Open Tailscale" else "Get Tailscale") else if (busy) "Hide" else "Cancel", onOther = if (off) context::openTailscale else null, danger = found.replaces != null,
    ) {
        Body(found.address, goatty.muted.c)
        when {
            off -> Body("Turn on Tailscale on this phone. Nothing is sent to the host outside of it.", goatty.warningTone.text.c)
            failed != null -> Body(failed.words(), goatty.dangerTone.text.c)
            found.replaces != null -> Body("This code has the name of ${found.replaces}, but another key. Go on only if goatty was set up anew there and the code comes from the computer itself.", goatty.warningTone.text.c)
            else -> Body("Then this phone can open terminals on it over Tailscale, until you unpair it.")
        }
    }
}

// ---- six digits ----

@Composable
fun PairScreen(state: AppState) {
    var address by rememberSaveable { mutableStateOf("") }
    var pairing by remember { mutableStateOf<Pairing?>(null) }
    var busy by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf<Throwable?>(null) }
    val context = LocalContext.current
    // Tells this page from another one like it that was opened since.
    val here = remember { booleanArrayOf(true) }
    DisposableEffect(Unit) { onDispose { here[0] = false } }
    // The host's page would show its question for nothing.
    DisposableEffect(pairing) {
        val shown = pairing
        onDispose { shown?.cancel() }
    }
    fun fail(why: Throwable) {
        busy = false
        pairing = null
        failed = why
    }
    PairPage(
        address, pairing?.let { it.name() to it.code() }, busy, failed,
        onAddress = {
            address = it
            failed = null
        },
        onStart = {
            busy = true
            failed = null
            state.run({ state.core.app.startPairing(address) }, done = {
                busy = false
                // Too late for a page that was left.
                if (here[0]) pairing = it else it.cancel()
            }, failed = ::fail)
        },
        onSame = {
            busy = true
            val p = pairing ?: return@PairPage
            state.run({ p.wait().also { state.core.reread(Topic.HOSTS) } }, done = {
                if (here[0]) state.replace(Screen.Host(it))
            }, failed = { if (pairing === p) fail(it) })
        },
        onOther = {
            pairing?.cancel()
            pairing = null
            state.say(if (busy) "Not paired" else "Not paired. Someone may be in between.")
            busy = false
        },
        onTailscale = context::openTailscale,
        onBack = { state.back() },
    )
}

@Composable
fun PairPage(
    address: String,
    /** The host's name and the digits, once it answered. */
    shown: Pair<String, String>?,
    busy: Boolean = false,
    failed: Throwable? = null,
    onAddress: (String) -> Unit = {},
    onStart: () -> Unit = {},
    onSame: () -> Unit = {},
    onOther: () -> Unit = {},
    onTailscale: () -> Unit = {},
    onBack: () -> Unit = {},
) {
    Page(
        "Compare six digits", onBack,
        bottom = {
            if (shown == null) {
                PrimaryButton("Continue", R.drawable.ic_arrow_right, Modifier.fillMaxWidth(), enabled = address.isNotBlank(), busy = busy, onClick = onStart)
            } else {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    QuietButton(if (busy) "Cancel" else "Different", R.drawable.ic_x, Modifier.weight(1f), onClick = onOther)
                    PrimaryButton(if (busy) "Waiting for the host" else "The same", R.drawable.ic_check, Modifier.weight(if (busy) 1.8f else 1f), busy = busy, onClick = onSame)
                }
            }
        },
    ) {
        if (shown == null) {
            if (failed is CoreException.TailscaleOff) TailscaleOff(onTailscale)
            Body("On the computer, open goatty's settings, go to Network and choose Show pairing code. Or run this there:", goatty.muted.c)
            Code("goattyd net pair")
            Field(
                address, onAddress, "Name or address in Tailscale", placeholder = "box.tail1234.ts.net", keyboard = PlainText, onGo = onStart.takeIf { address.isNotBlank() && !busy },
                error = failed?.takeIf { it !is CoreException.TailscaleOff }?.words(),
            )
        } else {
            val (name, code) = shown
            Digits("Does $name show the same digits?", code, if (busy) "Now confirm on the computer too." else "If they differ, someone is in between. Then don't pair.")
        }
    }
}

/** Six digits to compare with those on another screen. */
@Composable
fun Digits(question: String, code: String, below: String, icon: Int = R.drawable.ic_monitor) {
    Column(Modifier.fillMaxWidth().padding(vertical = 28.dp), Arrangement.spacedBy(16.dp), Alignment.CenterHorizontally) {
        IconTile(icon, goatty.accentText.c, 60.dp, goatty.accentSoft.c)
        Text(question, color = goatty.text.c, style = MaterialTheme.typography.titleLarge, textAlign = TextAlign.Center)
        Text(code, Modifier.semantics { contentDescription = code.toList().joinToString(" ") }, goatty.text.c, fontFamily = Mono, fontSize = 44.sp, letterSpacing = 2.sp)
        Body(below, goatty.muted.c, TextAlign.Center)
    }
}

/** What to do about it is in another app. */
@Composable
fun TailscaleOff(onOpen: () -> Unit) {
    val has = LocalContext.current.hasTailscale()
    Notice(goatty.warningTone, "Turn on Tailscale", if (has) "It's off on this phone. The app connects by itself once it's on." else "It isn't on this phone. Install it and sign in as on the computer.", R.drawable.ic_waypoints) {
        PrimaryButton(if (has) "Open Tailscale" else "Get Tailscale", R.drawable.ic_external_link, onClick = onOpen)
    }
}
