package dev.goatty.mobile.ui.hosts

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.core.Core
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
    QuestionDialog(q, hosts.find { it.host.id == q.hostId }?.let { hosts.nameOf(it.host) } ?: q.asker) { accept, fields, remember ->
        core.app.answer(q.id, accept, fields, remember)
        core.changed(dev.goatty.mobile.core.Topic.QUESTIONS)
    }
}

@Composable
fun QuestionDialog(q: Question, host: String, answer: (Boolean, List<String>, Boolean) -> Unit) {
    when (val kind = q.kind) {
        is QuestionKind.HostKey -> Ask(
            if (kind.knownBefore) "$host has another key" else "Is this $host?", "Yes, connect",
            { answer(true, emptyList(), false) }, { answer(false, emptyList(), false) }, outside = false,
        ) {
            Body(
                if (kind.knownBefore) "You connected to ${q.asker} before, but it now shows a key of another type. Compare it with the one on the computer."
                else "You connect to ${q.asker} for the first time. Compare its key with the one on the computer.",
            )
            Code("${kind.algorithm}\n${kind.fingerprint}")
            Body("To see it there, run:", goatty.muted.c)
            val file = kind.algorithm.removePrefix("ssh-").substringBefore("-").let { if (it == "sha2" || it.startsWith("ecdsa")) "ecdsa" else it }
            Code("ssh-keygen -lf /etc/ssh/ssh_host_${file}_key.pub")
        }
        is QuestionKind.Login -> {
            val fields = remember(q.id) { List(kind.fields.size) { TextFieldState() } }
            var keep by remember(q.id) { mutableStateOf(false) }
            Ask(
                kind.title.ifBlank { "Log in to $host" }, "Log in",
                { answer(true, fields.map { it.text.toString() }, keep) }, { answer(false, emptyList(), false) }, outside = false,
            ) {
                Body(q.asker, goatty.muted.c)
                if (kind.retry) Body("That wasn't right. Try again.", goatty.dangerTone.text.c)
                if (kind.instructions.isNotBlank()) Body(kind.instructions)
                kind.fields.forEachIndexed { i, f ->
                    val label = f.text.trim().trimEnd(':').ifEmpty { "Answer" }
                    if (f.visible) {
                        OutlinedTextField(fields[i], Modifier.fillMaxWidth(), label = { Text(label) }, keyboardOptions = PlainText, lineLimits = TextFieldLineLimits.SingleLine)
                    } else {
                        Secret(fields[i], label)
                    }
                }
                if (kind.canRemember) Check("Save it, encrypted on this phone", keep) { keep = it }
            }
        }
    }
}
