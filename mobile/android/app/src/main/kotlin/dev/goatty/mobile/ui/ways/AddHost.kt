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
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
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
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.Around
import dev.goatty.mobile.core.CoreException
import dev.goatty.mobile.core.FoundCode
import dev.goatty.mobile.core.Nearby
import dev.goatty.mobile.core.Pairing
import dev.goatty.mobile.core.TailnetWay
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
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

/** The ways a computer gets into the app. */
@Composable
fun AddHostScreen(state: AppState) = AddHostPage(
    lookAround(state), onNearby = { n -> n.host?.let { state.go(Screen.Host(it)) } ?: state.go(Screen.PairNearby(n)) },
    onBack = { state.back() }, onScan = { state.go(Screen.Scan) }, onAddress = { state.go(Screen.EditHost(null)) },
    onDigits = { state.go(Screen.Pair()) }, onImport = { state.go(Screen.Import) },
)

@Composable
fun AddHostPage(
    around: Around, onNearby: (Nearby) -> Unit = {}, onBack: () -> Unit = {}, onScan: () -> Unit = {}, onAddress: () -> Unit = {}, onDigits: () -> Unit = {}, onImport: () -> Unit = {},
) {
    Page("Add a host", onBack) {
        SectionTitle("In this network")
        Computers(around, onNearby)
        SectionTitle("Other ways")
        Group {
            Way(R.drawable.ic_scan_qr_code, "Scan a code", "Quickest, if goatty is there", onScan)
            Way(R.drawable.ic_keyboard, "Enter an address", "Any computer with SSH", onAddress)
        }
        Group {
            Way(R.drawable.ic_hash, "Compare six digits", "With goatty there, without a camera", onDigits)
            Way(R.drawable.ic_laptop, "Import from a computer", "The hosts in its SSH config", onImport)
        }
        SectionTitle("What the computer needs")
        Group {
            Item("SSH", "Comes with Linux and macOS. On a Mac, turn on Remote Login in its settings.", detailLines = 3, icon = R.drawable.ic_terminal)
            Item("goatty, if you like", "Keeps terminals running when you leave. The app can install its small part over SSH.", detailLines = 3, icon = R.drawable.ic_square_terminal)
            Item("Tailscale, for away from home", "Connects your devices wherever they are. It has to be on this phone too.", detailLines = 3, icon = R.drawable.ic_waypoints)
        }
    }
}

@Composable
private fun Way(icon: Int, title: String, detail: String, onClick: () -> Unit) =
    Item(title, detail, leading = { IconTile(icon) }, onClick = onClick, trailing = { Leads() })

// ---- codes ----

/** A code to pair with, waiting for a yes. [now]: it has one, so pairing starts by itself, once. */
class PairCode(val text: String, val found: FoundCode.Pair, now: Boolean = false) {
    var now = now
        private set

    /** Whether to start by itself. No second time, also not on a screen that was turned. */
    fun start() = now.also { now = false }
}

/**
 * Do what a scanned, pasted or opened code is for. [scanned]: with this app's camera, which is a yes to
 * pairing. Others can open links, and a clipboard holds what somebody else put there. [unknown]: it isn't one.
 */
fun AppState.useCode(text: String, scanned: Boolean = false, unknown: (String) -> Unit = ::say) = run(
    { core.app.readCode(text) },
    done = { found ->
        when (found) {
            is FoundCode.Pair -> code = PairCode(text, found, now = scanned && found.replaces == null)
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
    val context = LocalContext.current
    var busy by remember(code) { mutableStateOf(code.now) }
    var failed by remember(code) { mutableStateOf<Throwable?>(null) }
    val pair = {
            busy = true
            failed = null
            state.run(
                {
                    val next = if (code.found.others.isEmpty()) Screen.NextSteps(state.core.app.pairWithCode(code.text), true) else {
                        val all = state.core.app.pairWithCodes(code.text)
                        val problems = all.mapNotNull { p -> p.problem?.let { "${p.name}: $it" } }
                        val ids = all.mapNotNull { it.id }
                        if (ids.isEmpty()) throw CoreException.Failed(problems.joinToString("\n"))
                        Screen.Paired(ids, problems)
                    }
                    next.also { state.core.reread(Topic.HOSTS) }
                },
                // It goes on after the question was put away.
                done = {
                    if (state.code === code) {
                        state.code = null
                        state.replace(it)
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
    }
    LaunchedEffect(code) { if (code.start()) pair() }
    TailscaleBack(state, failed is CoreException.TailscaleOff, pair)
    AppBack(failed.isLost(), pair)
    PairDialog(code.found, busy, failed, pair, context::openTailscale) { state.code = null }
}

@Composable
fun PairDialog(found: FoundCode.Pair, busy: Boolean = false, failed: Throwable? = null, onPair: () -> Unit = {}, onTailscale: () -> Unit = {}, onDismiss: () -> Unit = {}) {
    val off = failed is CoreException.TailscaleOff
    Ask(
        if (busy) "Pairing with ${found.name}" else if (found.replaces != null) "Replace ${found.replaces}?" else if (found.known) "Pair with ${found.name} again?" else "Pair with ${found.name}?",
        if (busy) "Pairing" else if (failed != null) "Try again" else if (found.replaces != null) "Replace" else "Pair", onPair, onDismiss, enabled = !busy, outside = !busy,
        dismiss = if (busy) "Hide" else "Cancel", danger = found.replaces != null,
    ) {
        Body(found.address, goatty.muted.c)
        if (found.others.isNotEmpty()) Body("The code also pairs with ${found.others.joinToString()}.")
        when {
            off -> {
                val has = LocalContext.current.hasTailscale()
                Body(if (has) "Tailscale is off on this phone. Pairing goes on by itself once it's on." else "Tailscale isn't on this phone. Install it and sign in as on the computer.", goatty.warningTone.text.c)
                (failed as? CoreException.TailscaleOff)?.near?.let { Body("$it In the same Wi-Fi as the computer, pairing works without Tailscale too.") }
                if (!found.local) Body("On the computer, choose Allow local network next to the code and scan it again, and it works in the same Wi-Fi too.")
                QuietButton(if (has) "Open Tailscale" else "Get Tailscale", R.drawable.ic_external_link, onClick = onTailscale)
            }
            failed != null -> Body(failed.words(), goatty.dangerTone.text.c)
            found.replaces != null -> Body("This code has the name of ${found.replaces}, but another key. Go on only if goatty was set up anew there and the code comes from the computer itself.", goatty.warningTone.text.c)
            found.near -> Body("Then this phone can open terminals on it while both are in the same network, until you unpair it.")
            else -> Body("Then this phone can open terminals on it over Tailscale, until you unpair it.")
        }
    }
}

// ---- six digits ----

@Composable
fun PairScreen(state: AppState, known: String = "") {
    var address by rememberSaveable { mutableStateOf(known) }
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
    val start = {
        busy = true
        failed = null
        state.run({ state.core.app.startPairing(address) }, done = {
            busy = false
            // Too late for a page that was left.
            if (here[0]) pairing = it else it.cancel()
        }, failed = ::fail)
    }
    TailscaleBack(state, failed is CoreException.TailscaleOff, start)
    AppBack(failed.isLost(), start)
    // Nothing is left to enter.
    LaunchedEffect(Unit) { if (known.isNotEmpty()) start() }
    PairPage(
        address, pairing?.let { it.name() to it.code() }, busy, failed,
        onAddress = {
            address = it
            failed = null
        },
        onStart = start,
        onSame = {
            busy = true
            val p = pairing ?: return@PairPage
            state.run({ p.wait().also { state.core.reread(Topic.HOSTS) } }, done = {
                if (here[0]) state.replace(Screen.NextSteps(it, true))
            }, failed = { if (pairing === p) fail(it) })
        },
        onOther = {
            pairing?.cancel()
            pairing = null
            state.say(if (busy) "Not paired" else "Not paired. Don't confirm it on the host: someone may be in between.")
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
            // Next is what the notice says, and then it goes on by itself.
            if (shown == null && failed is CoreException.TailscaleOff) {
                QuietButton("Try again", R.drawable.ic_refresh, Modifier.fillMaxWidth(), enabled = address.isNotBlank(), onClick = onStart)
            } else if (shown == null) {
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
            if (failed is CoreException.TailscaleOff) TailscaleOff(onOpen = onTailscale)
            Body("On the computer, open goatty's settings, go to Network and choose Show pairing code. Or run this there:", goatty.muted.c)
            Code("goattyd net pair")
            Field(
                address, onAddress, "Name in Tailscale or address", placeholder = "box.tail1234.ts.net", keyboard = PlainText, onGo = onStart.takeIf { address.isNotBlank() && !busy },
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

/** The host's own network was tried and didn't lead to it. */
private fun Throwable?.isLost() = this is CoreException.NotReached || (this as? CoreException.TailscaleOff)?.near != null

/** Tries again when one comes back to the app, while [waiting] for a way to the host: from the phone's settings, for example. */
@Composable
private fun AppBack(waiting: Boolean, onBack: () -> Unit) = LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { if (waiting) onBack() }

/** Goes on once Tailscale is on again, while [waiting] for it. */
@Composable
private fun TailscaleBack(state: AppState, waiting: Boolean, onBack: () -> Unit) {
    val go by rememberUpdatedState(onBack)
    val owner = LocalLifecycleOwner.current
    if (waiting) LaunchedEffect(owner) {
        var off = false
        owner.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                // An address that is the same in every tailnet.
                if (withContext(Dispatchers.IO) { state.core.tailnetWay("100.100.100.100") } == TailnetWay.Off) off = true
                else if (off) {
                    go()
                    return@repeatOnLifecycle
                }
                delay(1_000)
            }
        }
    }
}

/** What to do about it is in another app. [near]: it would do to be in the host's network. */
@Composable
fun TailscaleOff(near: Boolean = false, onOpen: () -> Unit) {
    val has = LocalContext.current.hasTailscale()
    val off = when {
        !has -> "It isn't on this phone. Install it and sign in as on the computer."
        near -> "The host isn't in this network, and Tailscale is off on this phone. The app connects by itself once it's on."
        else -> "It's off on this phone. The app connects by itself once it's on."
    }
    Notice(goatty.warningTone, "Turn on Tailscale", off, R.drawable.ic_waypoints) {
        PrimaryButton(if (has) "Open Tailscale" else "Get Tailscale", R.drawable.ic_external_link, onClick = onOpen)
    }
}
