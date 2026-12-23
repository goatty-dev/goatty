package dev.goatty.mobile.ui.hosts

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusDirection
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.input.ImeAction
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.core.Core
import dev.goatty.mobile.core.KeyUse
import dev.goatty.mobile.core.Question
import dev.goatty.mobile.core.QuestionKind
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.Code
import dev.goatty.mobile.ui.Secret
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty

/** What a login needs to know, over whatever is on screen. */
@Composable
fun Questions(core: Core) {
    val questions by core.questions.collectAsStateWithLifecycle()
    val hosts by core.hosts.collectAsStateWithLifecycle()
    val q = questions.firstOrNull() ?: return
    // It may come from a jump host, and then that's the one to name.
    val to = hosts.find { it.host.id == q.hostId }?.let { hosts.nameOf(it.host) }?.takeIf { it != q.name }
    QuestionDialog(q, to) { accept, fields, remember ->
        core.app.answer(q.id, accept, fields, remember)
        core.changed(dev.goatty.mobile.core.Topic.QUESTIONS)
    }
}

@Composable
fun QuestionDialog(q: Question, /** Where the way through the one that asks leads. */ to: String? = null, answer: (Boolean, List<String>, Boolean) -> Unit) {
    val host = q.name
    when (val kind = q.kind) {
        is QuestionKind.HostKey -> Ask(
            if (kind.knownBefore) "$host has another key" else "Is this $host?", "Yes, connect",
            { answer(true, emptyList(), false) }, { answer(false, emptyList(), false) }, outside = false,
        ) {
            Body(q.asker + if (to != null) ", on the way to $to" else "", goatty.muted.c)
            Body(if (kind.knownBefore) "It now shows a key of another type. Compare it with the one on the host." else "This phone doesn't know its key yet. Compare it with the one on the host.")
            Code("${kind.algorithm}\n${kind.fingerprint}")
            Body("To see it there, run:", goatty.muted.c)
            val file = kind.algorithm.removePrefix("ssh-").substringBefore("-").let { if (it == "sha2" || it.startsWith("ecdsa")) "ecdsa" else it }
            Code("ssh-keygen -lf /etc/ssh/ssh_host_${file}_key.pub")
        }
        is QuestionKind.UseKey -> {
            val purpose = kind.purpose
            Ask(
                "Use your key on $host?", "Allow once",
                { answer(true, emptyList(), false) }, { answer(false, emptyList(), false) }, outside = false, dismiss = "Refuse",
            ) {
                Body(
                    when (purpose) {
                        is KeyUse.Login -> "A program there wants to sign in to another computer. The user it names:"
                        is KeyUse.Signature -> if (purpose.namespace == "git") "A program there wants to sign a Git commit or tag." else "A program there wants to sign something. What it says it's for:"
                        KeyUse.Unknown -> "A program there wants a signature and doesn't say what for."
                    },
                    if (purpose == KeyUse.Unknown) goatty.warningTone.text.c else goatty.text.c,
                )
                // The host's own words, set apart from the app's.
                when (purpose) {
                    is KeyUse.Login -> Code(purpose.user.ifBlank { "(none)" })
                    is KeyUse.Signature -> if (purpose.namespace != "git") Code(purpose.namespace.ifBlank { "(nothing)" })
                    KeyUse.Unknown -> {}
                }
                Body("With this key:", goatty.muted.c)
                Code("${kind.key}\n${kind.fingerprint}")
                Body("The key itself stays on this phone. Refuse it if you didn't just start something that needs it.", goatty.muted.c)
            }
        }
        is QuestionKind.Login -> {
            val fields = remember(q.id) { List(kind.fields.size) { TextFieldState() } }
            // Whoever saved the old password wants the new one saved too.
            var keep by remember(q.id) { mutableStateOf(kind.savedRefused) }
            val first = remember(q.id) { FocusRequester() }
            val focus = LocalFocusManager.current
            val signIn = { answer(true, fields.map { it.text.toString() }, keep) }
            LaunchedEffect(q.id) { if (fields.isNotEmpty()) first.requestFocus() }
            Ask(
                kind.title.ifBlank { "Sign in to $host" }, "Sign in", signIn, { answer(false, emptyList(), false) }, outside = false,
            ) {
                Body(q.asker + if (to != null) ", on the way to $to" else "", goatty.muted.c)
                if (kind.savedRefused) Body("The host didn't accept the saved password.", goatty.dangerTone.text.c)
                else if (kind.retry) Body("That wasn't right. Try again.", goatty.dangerTone.text.c)
                if (kind.instructions.isNotBlank()) Body(kind.instructions)
                kind.fields.forEachIndexed { i, f ->
                    val label = f.text.trim().trimEnd(':').ifEmpty { "Answer" }
                    val last = i == fields.lastIndex
                    val go = { if (last) signIn() else focus.moveFocus(FocusDirection.Next) }
                    val at = if (i == 0) Modifier.focusRequester(first) else Modifier
                    if (f.visible) {
                        OutlinedTextField(
                            fields[i], at.fillMaxWidth(), label = { Text(label) }, keyboardOptions = if (last) PlainText.copy(imeAction = ImeAction.Go) else PlainText,
                            onKeyboardAction = { go() }, lineLimits = TextFieldLineLimits.SingleLine,
                        )
                    } else {
                        Secret(fields[i], label, at, onGo = { go() })
                    }
                }
                if (kind.canRemember) Check("Save it, encrypted on this phone", keep) { keep = it }
            }
        }
    }
}
