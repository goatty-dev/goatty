package dev.goatty.mobile.ui.hosts

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.Checkbox
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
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
import dev.goatty.mobile.core.SshKey
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.core.parseAddress
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.ChoiceItem
import dev.goatty.mobile.ui.Field
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Leads
import dev.goatty.mobile.ui.LocalWindow
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.Secret
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.Segments
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.keys.words
import dev.goatty.mobile.ui.words

val PlainText = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, KeyboardType.Uri, ImeAction.Next)
val PasswordText = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, KeyboardType.Password, ImeAction.Done)

@Composable
fun EditHostScreen(state: AppState, id: String?) {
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
    // What the login uses has to be plain to see: one of the two, never something chosen in silence.
    var byKey by rememberSaveable { mutableStateOf(old?.key != null) }
    var jump by rememberSaveable { mutableStateOf(old?.jump) }
    var daemon by rememberSaveable { mutableStateOf(old?.daemon.orEmpty()) }
    var advanced by rememberSaveable { mutableStateOf(old?.jump != null || old?.daemon != null) }
    var error by remember { mutableStateOf<String?>(null) }
    var keyError by remember { mutableStateOf(false) }
    var inAddress by remember { mutableStateOf(false) }
    var pick by remember { mutableStateOf<String?>(null) }

    // Back from making the first key: it's the one.
    LaunchedEffect(keys, byKey) { if (byKey && keys.none { it.id == key }) key = keys.singleOrNull()?.id }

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
        if (byKey && keys.none { it.id == key }) {
            keyError = true
            return
        }
        val host = Host(
            id = old?.id.orEmpty(), name = name, address = address, port = number, user = user, key = key.takeIf { byKey }, jump = jump,
            daemon = daemon.ifBlank { null }, lastUsed = old?.lastUsed ?: 0uL,
        )
        val secret = password.text.toString().ifEmpty { if (forgetPassword) "" else null }
        state.run(
            { state.core.app.saveHost(host, secret).also { state.core.reread(Topic.HOSTS) } },
            done = {
                state.back()
                if (connect) {
                    state.core.app.connect(it)
                    state.go(Screen.Host(it))
                }
            },
            failed = { error = it.words() },
        )
    }

    val saved = old?.hasPassword == true && !forgetPassword
    HostForm(
        old?.label, address, error, user, port, name, byKey, keys, key, keyError, password, saved, advanced,
        jump?.let { j -> hosts.find { it.host.id == j }?.host?.let(hosts::nameOf) }, daemon,
        FormActions(
            back = { state.back() }, delete = { pick = "delete" }, save = ::save,
            address = { address = it; error = null }, addressFocus = { if (inAddress && !it) spread(); inAddress = it },
            user = { user = it }, port = { port = it.filter(Char::isDigit).take(5) }, name = { name = it },
            byKey = {
                byKey = it
                keyError = false
            },
            key = { key = it; keyError = false }, keys = { state.go(Screen.Keys) },
            forgetPassword = { forgetPassword = true }, advanced = { advanced = !advanced }, jump = { pick = "jump" }, daemon = { daemon = it },
        ),
    )

    when (pick) {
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
                        if (state.top == Screen.Host(old!!.id)) state.back()
                    },
                )
            },
        ) { Body("Its address and password are deleted from this phone. Sessions on the host keep running.") }
    }
}

class FormActions(
    val back: () -> Unit = {},
    val delete: () -> Unit = {},
    val save: (connect: Boolean) -> Unit = {},
    val address: (String) -> Unit = {},
    val addressFocus: (Boolean) -> Unit = {},
    val user: (String) -> Unit = {},
    val port: (String) -> Unit = {},
    val name: (String) -> Unit = {},
    val byKey: (Boolean) -> Unit = {},
    val key: (String) -> Unit = {},
    val keys: () -> Unit = {},
    val forgetPassword: () -> Unit = {},
    val advanced: () -> Unit = {},
    val jump: () -> Unit = {},
    val daemon: (String) -> Unit = {},
)

@Composable
fun HostForm(
    /** Its name before the change; null: a new one. */
    old: String?,
    address: String,
    error: String?,
    user: String,
    port: String,
    name: String,
    byKey: Boolean,
    keys: List<SshKey>,
    key: String?,
    keyError: Boolean,
    password: TextFieldState,
    savedPassword: Boolean,
    advanced: Boolean,
    jump: String?,
    daemon: String,
    act: FormActions = FormActions(),
) {
    Page(
        if (old == null) "Add a host" else "Edit $old",
        onBack = act.back,
        actions = { if (old != null) IconAction(R.drawable.ic_trash, "Remove this host", onClick = act.delete) },
        bottom = {
            val save: @Composable (Modifier) -> Unit = { QuietButton("Save", R.drawable.ic_save, it, enabled = address.isNotBlank()) { act.save(false) } }
            val connect: @Composable (Modifier) -> Unit = { PrimaryButton("Save and connect", R.drawable.ic_plug, it, enabled = address.isNotBlank()) { act.save(true) } }
            if (LocalWindow.current.low) Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                save(Modifier.fillMaxWidth())
                connect(Modifier.fillMaxWidth())
            } else Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp)) {
                save(Modifier.weight(1f))
                connect(Modifier.weight(1.7f))
            }
        },
    ) {
        Field(
            address, act.address, "Address", Modifier.onFocusChanged { act.addressFocus(it.isFocused) },
            placeholder = "me@192.168.1.20", error = error, keyboard = PlainText,
        )
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Field(user, act.user, "User", Modifier.weight(1f), keyboard = PlainText)
            Field(port, act.port, "Port", Modifier.width(104.dp), keyboard = PlainText.copy(keyboardType = KeyboardType.Number))
        }
        Field(name, act.name, "Name (optional)", placeholder = address.ifBlank { null })

        SectionTitle("Sign in with")
        Segments(listOf(false to "Password", true to "SSH key"), byKey, icons = listOf(R.drawable.ic_lock, R.drawable.ic_key_round), onPick = act.byKey)
        if (byKey) {
            if (keys.isEmpty()) {
                Body("No keys on this phone yet.", if (keyError) goatty.dangerTone.text.c else goatty.muted.c)
            } else {
                Group { for (k in keys) ChoiceItem(k.name, k.home.words(), k.id == key) { act.key(k.id) } }
                if (keyError) Body("Choose the key to sign in with.", goatty.dangerTone.text.c)
            }
            QuietButton(if (keys.isEmpty()) "Add a key" else "Manage keys", if (keys.isEmpty()) R.drawable.ic_plus else R.drawable.ic_key_round, onClick = act.keys)
            if (savedPassword) SavedPassword("Used if the key is refused.", act.forgetPassword)
        } else {
            if (savedPassword) SavedPassword("Encrypted on this phone.", act.forgetPassword)
            Secret(password, if (savedPassword) "New password" else "Password", hint = if (savedPassword) null else "Leave it empty to be asked each time.")
        }

        Group(Modifier.padding(top = 14.dp)) {
            Item("Advanced", icon = R.drawable.ic_sliders, onClick = act.advanced, trailing = {
                Glyph(if (advanced) R.drawable.ic_chevron_up else R.drawable.ic_chevron_down, if (advanced) "Hide" else "Show", 18.dp, goatty.faint.c, Modifier.padding(end = 6.dp))
            })
            if (advanced) Item("Connect through", jump ?: "Directly", R.drawable.ic_server, onClick = act.jump, trailing = { Leads() })
        }
        if (advanced) Field(daemon, act.daemon, "Path of goattyd", placeholder = "Found by itself", keyboard = PlainText, mono = true)
    }
}

@Composable
private fun SavedPassword(what: String, onForget: () -> Unit) = Group {
    Item("Saved password", what, R.drawable.ic_lock, trailing = { IconAction(R.drawable.ic_trash, "Forget the saved password", onClick = onForget) })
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
    Ask(title, null, onDismiss, onDismiss) {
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
