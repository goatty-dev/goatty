package dev.goatty.mobile.ui.hosts

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.Checkbox
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.Host
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.core.parseAddress
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.Card
import dev.goatty.mobile.ui.ChoiceItem
import dev.goatty.mobile.ui.Field
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Line
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.Secret
import dev.goatty.mobile.ui.words

val PlainText = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, KeyboardType.Uri, ImeAction.Next)
val PasswordText = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, KeyboardType.Password, ImeAction.Done)

@Composable
fun EditComputerScreen(state: AppState, id: String?) {
    val hosts by state.core.hosts.collectAsStateWithLifecycle()
    val keys by state.core.keys.collectAsStateWithLifecycle()
    val old = remember(id) { hosts.find { it.host.id == id }?.host }
    var name by rememberSaveable { mutableStateOf(old?.name.orEmpty()) }
    var address by rememberSaveable { mutableStateOf(old?.address.orEmpty()) }
    var port by rememberSaveable { mutableStateOf((old?.port ?: 22u).toString()) }
    var user by rememberSaveable { mutableStateOf(old?.user.orEmpty()) }
    // Not saveable: a password doesn't belong in the saved state.
    val password = remember { TextFieldState() }
    var forgetPassword by rememberSaveable { mutableStateOf(false) }
    var key by rememberSaveable { mutableStateOf(old?.key) }
    var jump by rememberSaveable { mutableStateOf(old?.jump) }
    var daemon by rememberSaveable { mutableStateOf(old?.daemon.orEmpty()) }
    var advanced by rememberSaveable { mutableStateOf(old?.jump != null || old?.daemon != null) }
    var error by remember { mutableStateOf<String?>(null) }
    var inAddress by remember { mutableStateOf(false) }
    var pick by remember { mutableStateOf<String?>(null) }

    /** `ssh -p 2222 me@host` or `me@host:2222`, spread over the fields. */
    fun spread() {
        val p = parseAddress(address)
        if (p.address.isNotEmpty()) address = p.address
        p.user?.let { user = it }
        p.port?.let { port = it.toString() }
    }

    fun save(connect: Boolean) {
        spread()
        val number = port.toUShortOrNull()
        if (number == null || number.toInt() == 0) {
            error = "The port is a number from 1 to 65535."
            return
        }
        val host = Host(
            id = old?.id.orEmpty(), name = name, address = address, port = number, user = user, key = key, jump = jump,
            daemon = daemon.ifBlank { null }, lastUsed = old?.lastUsed ?: 0uL,
        )
        val secret = password.text.toString().ifEmpty { if (forgetPassword) "" else null }
        state.run(
            { state.core.app.saveHost(host, secret).also { state.core.reread(Topic.HOSTS) } },
            done = {
                state.back()
                if (connect) {
                    state.core.app.connect(it)
                    state.go(Screen.Computer(it))
                }
            },
            failed = { error = it.words() },
        )
    }

    Page(
        if (old == null) "Add a computer" else "Edit ${old.label}",
        onBack = { state.back() },
        actions = {
            if (old != null) IconAction(R.drawable.ic_trash, "Remove this computer") { pick = "delete" }
        },
        bottom = {
            Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp)) {
                QuietButton("Save", Modifier.weight(1f)) { save(false) }
                PrimaryButton("Save and connect", Modifier.weight(1.6f), enabled = address.isNotBlank()) { save(true) }
            }
        },
    ) {
        Field(
            address, { address = it; error = null }, "Address", Modifier.onFocusChanged { if (inAddress && !it.isFocused) spread(); inAddress = it.isFocused },
            placeholder = "devbox.local or user@192.168.1.20", hint = "A name, an IP address, or a whole ssh command.", error = error, keyboard = PlainText,
        )
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Field(user, { user = it }, "User", Modifier.weight(1f), keyboard = PlainText)
            Field(port, { port = it.filter(Char::isDigit).take(5) }, "Port", Modifier.width(104.dp), keyboard = PlainText.copy(keyboardType = KeyboardType.Number))
        }
        Field(name, { name = it }, "Name", placeholder = address.ifBlank { null }, hint = "What you call it. Optional.")
        Card {
            val chosen = keys.find { it.id == key }
            Item(
                "SSH key", chosen?.name ?: "None. goatty can set one up after the first login.", R.drawable.ic_key_round,
                onClick = { pick = "key" },
            )
        }
        val saved = old?.hasPassword == true && !forgetPassword
        Secret(
            password, if (saved) "New password" else "Password",
            hint = if (saved) "One is saved. Leave this empty to keep it." else "Optional. Kept encrypted on this phone; asked for if it's empty.",
        )
        if (old?.hasPassword == true) Check("Forget the saved password", forgetPassword) { forgetPassword = it }
        if (!advanced) {
            QuietButton("More options") { advanced = true }
        } else {
            Card {
                val via = hosts.find { it.host.id == jump }?.host
                Item("Connect through", via?.let(hosts::nameOf) ?: "Directly", R.drawable.ic_server, onClick = { pick = "jump" })
            }
            Field(daemon, { daemon = it }, "Path of goattyd there", placeholder = "Found by itself", keyboard = PlainText, mono = true)
        }
    }

    when (pick) {
        "key" -> Choose("SSH key", listOf(null to "None") + keys.map { it.id to it.name }, key, { pick = null }) { key = it }
        "jump" -> Choose(
            "Connect through", listOf(null to "Directly") + hosts.filter { it.host.id != id }.map { it.host.id to hosts.nameOf(it.host) }, jump, { pick = null },
        ) { jump = it }
        "delete" -> Ask(
            "Remove ${old?.label}?", "Remove", danger = true, onDismiss = { pick = null },
            onConfirm = {
                pick = null
                state.run(
                    { state.core.app.forgetHost(old!!.id); state.core.reread(Topic.HOSTS) },
                    done = {
                        state.back()
                        if (state.top == Screen.Computer(old!!.id)) state.back()
                    },
                )
            },
        ) { Body("Its address and saved password are deleted from this phone. Sessions on the computer keep running.") }
    }
}

@Composable
fun Check(text: String, on: Boolean, onChange: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth().clickable { onChange(!on) }, verticalAlignment = Alignment.CenterVertically) {
        Checkbox(on, onChange)
        Text(text)
    }
}

@Composable
fun <T> Choose(title: String, choices: List<Pair<T, String>>, chosen: T, onDismiss: () -> Unit, onPick: (T) -> Unit) {
    Ask(title, "Done", onDismiss, onDismiss) {
        Column {
            for ((value, label) in choices) {
                ChoiceItem(label, selected = value == chosen) {
                    onPick(value)
                    onDismiss()
                }
            }
        }
    }
}
