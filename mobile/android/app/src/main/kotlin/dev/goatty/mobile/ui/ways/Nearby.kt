package dev.goatty.mobile.ui.ways

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.Around
import dev.goatty.mobile.core.Nearby
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.core.around
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.Code
import dev.goatty.mobile.ui.Field
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconTile
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Leads
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.words
import java.util.Locale

/** The computers around, while this is on screen. */
@Composable
fun lookAround(state: AppState): Around {
    val owner = LocalLifecycleOwner.current
    val around by produceState(Around(), owner) { owner.repeatOnLifecycle(Lifecycle.State.STARTED) { state.core.around().collect { value = it } } }
    return around
}

private fun Nearby.icon() = when (os) {
    "macos" -> R.drawable.ic_command
    "linux" -> R.drawable.ic_linux
    else -> R.drawable.ic_monitor
}

private val Nearby.shown get() = name.ifBlank { address }

@Composable
fun Computers(around: Around, onPick: (Nearby) -> Unit) = Group {
    for (n in around.found) {
        val state = if (n.host != null) "You have it already" else if (n.pairing) "Ready to pair" else n.address
        Item(n.shown, state, leading = { IconTile(n.icon(), if (n.pairing && n.host == null) goatty.accentText.c else goatty.text.c) }, onClick = { onPick(n) }, trailing = { Leads() })
    }
    if (around.found.isEmpty()) when {
        !around.network -> Item("No Wi-Fi", "Join the network of a computer with goatty to find it here.", leading = { IconTile(R.drawable.ic_wifi, goatty.muted.c) }, detailLines = 3)
        !around.sure -> Item("Looking for computers", "Those with goatty show up here.", leading = { IconTile(R.drawable.ic_wifi, goatty.muted.c) }, trailing = { Spinner() })
        else -> Item(
            "No computer found yet", "On the computer, open goatty's settings, go to Network and turn on Discoverable on local network.", leading = { IconTile(R.drawable.ic_wifi, goatty.muted.c) },
            detailLines = 4, trailing = { Spinner() },
        )
    }
}

@Composable
fun PairNearbyScreen(state: AppState, computer: Nearby) {
    val around = lookAround(state)
    // It may have another address by now.
    val now = around.found.find { it.key == computer.key } ?: computer.copy(pairing = computer.pairing && !around.sure)
    var code by rememberSaveable { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf<String?>(null) }
    PairNearbyPage(
        now, code, busy, failed,
        onCode = {
            code = it
            failed = null
        },
        onPair = {
            busy = true
            failed = null
            state.run({ state.core.app.pairNearby(now.address, now.port, now.key, code).also { state.core.reread(Topic.HOSTS) } }, done = {
                // It goes on after the page was left.
                val here = state.stack.lastOrNull()
                if (here is Screen.PairNearby && here.computer.key == computer.key) state.replace(Screen.NextSteps(it, true)) else state.say("Paired with ${now.shown}")
            }, failed = {
                busy = false
                failed = it.words()
            })
        },
        onDigits = { state.go(Screen.Pair("${now.address}:${now.port}")) },
        onBack = { state.back() },
    )
}

/** A code has 8 letters and digits. The core knows which ones look alike. */
internal fun isWholeCode(typed: String) = typed.count { it.isLetterOrDigit() } == 8

/** As it stands on the computer. What's typed stays as it is: a keyboard loses letters when somebody else changes them. */
private val Capitals = VisualTransformation { TransformedText(AnnotatedString(it.text.uppercase(Locale.ROOT)), OffsetMapping.Identity) }

@Composable
fun PairNearbyPage(
    computer: Nearby, code: String, busy: Boolean = false, failed: String? = null,
    onCode: (String) -> Unit = {}, onPair: () -> Unit = {}, onDigits: () -> Unit = {}, onBack: () -> Unit = {},
) {
    val whole = isWholeCode(code)
    Page(
        "Pair with ${computer.shown}", onBack,
        bottom = { PrimaryButton("Pair", R.drawable.ic_link, Modifier.fillMaxWidth(), enabled = whole, busy = busy, onClick = onPair) },
    ) {
        if (computer.pairing) Body("Enter the short code that ${computer.shown} shows.", goatty.muted.c) else {
            Body("On ${computer.shown}, open goatty's settings, go to Network and choose Show pairing code. Or run this there:", goatty.muted.c)
            Code("goattyd net pair --lan")
        }
        Field(
            code, { onCode(it.take(16)) }, "Code", placeholder = "H7K9-M2PR", error = failed, mono = true, look = Capitals,
            // Not as a password: the phone would offer to keep it.
            keyboard = KeyboardOptions(KeyboardCapitalization.Characters, autoCorrectEnabled = false, KeyboardType.Ascii, ImeAction.Go), onGo = { if (whole && !busy) onPair() },
        )
        QuietButton("Compare six digits instead", R.drawable.ic_hash, Modifier.fillMaxWidth().padding(top = 8.dp), enabled = !busy, onClick = onDigits)
    }
}
