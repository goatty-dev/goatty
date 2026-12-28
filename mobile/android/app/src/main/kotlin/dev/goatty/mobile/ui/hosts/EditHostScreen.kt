package dev.goatty.mobile.ui.hosts

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.Checkbox
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.Address
import dev.goatty.mobile.core.Host
import dev.goatty.mobile.core.SshKey
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.core.Way
import dev.goatty.mobile.core.parseAddress
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.ChoiceItem
import dev.goatty.mobile.ui.ChoiceRow
import dev.goatty.mobile.ui.Field
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.LocalWindow
import dev.goatty.mobile.ui.Option
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.Secret
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.Segments
import dev.goatty.mobile.ui.SwitchItem
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.keys.words
import dev.goatty.mobile.ui.tile
import dev.goatty.mobile.ui.words

val PlainText = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, KeyboardType.Uri, ImeAction.Next)
val PasswordText = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, KeyboardType.Password, ImeAction.Done)

/** What was typed as an address has a port that isn't one: `box:99999`. */
private fun badPort(typed: String): Boolean {
    val tail = Regex("""^(?:.*@)?(?:\[.*]|[^:\[\]]*):([^:]*)$""").find(typed.trim())?.groupValues?.get(1) ?: return false
    return (tail.toUShortOrNull() ?: 0u) == 0.toUShort()
}

@Composable
fun EditHostScreen(state: AppState, id: String?) {
    // Another code came while the form was open: that's another form.
    var nth by rememberSaveable { mutableIntStateOf(0) }
    LaunchedEffect(state.drafts) { if (id == null && state.draft != null) nth++ }
    key(nth) { HostEditor(state, id) }
}

@Composable
private fun HostEditor(state: AppState, id: String?) {
    val hosts by state.core.hosts.collectAsStateWithLifecycle()
    val keys by state.core.keys.collectAsStateWithLifecycle()
    val old = remember(id) { hosts.find { it.host.id == id }?.host }
    // It's only one way to a computer that has more.
    val others = old != null && hosts.ways(old.id).size > 1
    // What a scanned code says about a new host.
    val draft = remember { state.draft.also { state.draft = null }.takeIf { id == null } }
    val from = old ?: draft
    var name by rememberSaveable { mutableStateOf(from?.name.orEmpty()) }
    var address by rememberSaveable { mutableStateOf(from?.address.orEmpty()) }
    var port by rememberSaveable { mutableStateOf((from?.port ?: 22u).toString()) }
    var user by rememberSaveable { mutableStateOf(from?.user.orEmpty()) }
    // Not saveable: a password doesn't belong in the saved state.
    val password = remember { TextFieldState() }
    var forgetPassword by rememberSaveable { mutableStateOf(false) }
    var key by rememberSaveable { mutableStateOf(old?.key) }
    // What the login uses has to be plain to see: one of the two, never something chosen in silence.
    var byKey by rememberSaveable { mutableStateOf(old?.key != null) }
    var jump by rememberSaveable { mutableStateOf(old?.jump) }
    var daemon by rememberSaveable { mutableStateOf(old?.daemon.orEmpty()) }
    var more by rememberSaveable(stateSaver = More.Saver) { mutableStateOf(from?.let(::More) ?: More()) }
    val expected = rememberSaveable { from?.expectedKeys.orEmpty() }
    val codeWay = rememberSaveable { from?.let { listOf(it.address, it.port.toString()) + More(it).routes }.orEmpty() }
    // What the code said about the key goes for the addresses it named, no others.
    val checked = expected.isNotEmpty() && listOf(address, port) + more.routes == codeWay
    // Whatever isn't as usual has to be seen, above all what a code brought along.
    var advanced by rememberSaveable { mutableStateOf(old?.jump != null || old?.daemon != null || (from != null && more != More())) }
    var error by remember { mutableStateOf<String?>(null) }
    var keyError by remember { mutableStateOf(false) }
    var inAddress by remember { mutableStateOf(false) }
    var pick by remember { mutableStateOf<String?>(null) }
    // Saving ends this many shells, which has to be agreed to: then, whether to connect too.
    var ending by remember { mutableStateOf<Pair<UInt, Boolean>?>(null) }

    // Back from making the first key: it's the one.
    LaunchedEffect(keys, byKey) { if (byKey && keys.none { it.id == key }) key = keys.singleOrNull()?.id }

    /** `ssh -p 2222 me@host` or `me@host:2222`, spread over the fields. */
    fun spread() {
        val p = parseAddress(address)
        if (p.address.isNotEmpty()) address = p.address
        p.user?.let { user = it }
        p.port?.let { port = it.toString() }
    }

    fun save(connect: Boolean, sure: Boolean = false) {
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
        more.routes.find(::badPort)?.let {
            error = "The port in $it isn't a number from 1 to 65535."
            return
        }
        val others = more.routes.filter { it.isNotBlank() }.map { r -> parseAddress(r).let { Address(it.address, it.port ?: number) } }
        val host = Host(
            id = old?.id.orEmpty(), name = name, address = address, port = number, user = user, key = key.takeIf { byKey }, jump = jump,
            daemon = daemon.ifBlank { null }, lastUsed = old?.lastUsed ?: 0uL,
            way = if (old?.way == Way.TAILSCALE) Way.TAILSCALE else if (more.kept) Way.GOATTYD else Way.SHELL, routes = others,
            onConnect = more.onConnect.ifBlank { null }, forwardAgent = more.forwardAgent, tailnet = old?.tailnet, expectedKeys = if (checked) expected else emptyList(),
        )
        if (!sure) state.core.app.shellsEndedBy(host).let {
            if (it > 0u) {
                ending = it to connect
                return
            }
        }
        val secret = password.text.toString().ifEmpty { if (forgetPassword) "" else null }
        state.run(
            { state.core.app.saveHost(host, secret).also { state.core.reread(Topic.HOSTS) } },
            done = {
                state.toHosts(it.takeIf { connect })
                if (connect) {
                    state.core.app.connect(it)
                }
            },
            failed = { error = it.words() },
        )
    }

    if (old?.way == Way.TAILSCALE) {
        TailscaleHostForm(old, name, error, { name = it }, { save(false) }, { pick = "delete" }, { state.back() })
    } else {
    val saved = old?.hasPassword == true && !forgetPassword
    HostForm(
        old?.label, address, error, user, port, name, byKey, keys, key, keyError, password, saved, advanced,
        jump, daemon,
        FormActions(
            back = { state.back() }, delete = { pick = "delete" }, save = ::save,
            address = { address = it; error = null }, addressFocus = { if (inAddress && !it) spread(); inAddress = it },
            user = { user = it; error = null }, port = { port = it.filter(Char::isDigit).take(5); error = null }, name = { name = it },
            byKey = {
                byKey = it
                keyError = false
            },
            key = { key = it; keyError = false }, keys = { state.go(Screen.Keys) },
            forgetPassword = { forgetPassword = true }, advanced = { advanced = !advanced }, jump = { jump = it; error = null }, daemon = { daemon = it; error = null },
            more = { more = it; error = null },
        ),
        listOf(Option(null, "Directly", icon = R.drawable.ic_smartphone)) + hosts.filter { it.host.id != id && it.host.way != Way.TAILSCALE }.map { Option(it.host.id, hosts.nameAbove(it.host, Host::route), it.host.route, it.icon()) },
        more, checked = checked && old == null,
    )
    }

    ending?.let { (count, connect) ->
        Ask("Save and end open shells?", "Save", { ending = null; save(connect, sure = true) }, { ending = null }, danger = true) {
            Body((if (count == 1u) "1 shell is open on ${old?.label}. It ends" else "$count shells are open on ${old?.label}. They end") + ", because the app has to connect again for this change.")
        }
    }
    when (pick) {
        "delete" -> Ask(
            if (others) "Remove this connection?" else "Remove ${old?.label}?", "Remove", danger = true, onDismiss = { pick = null },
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
        ) {
            Body(
                if (others) "${old?.label} stays, with its other connections." else when (old?.way) {
                    Way.TAILSCALE -> "Its address is deleted from this phone. Sessions on the host keep running. To use it again, pair again."
                    Way.SHELL -> "Its address and password are deleted from this phone. Open shells end."
                    else -> "Its address and password are deleted from this phone. Sessions on the host keep running."
                },
            )
        }
    }
}

/** What most hosts don't need. */
data class More(
    /** goattyd keeps the terminals. */
    val kept: Boolean = true,
    /** Other addresses, as typed. */
    val routes: List<String> = emptyList(),
    val onConnect: String = "",
    val forwardAgent: Boolean = false,
) {
    constructor(h: Host) : this(
        h.way != Way.SHELL,
        h.routes.map { r -> if (r.port == h.port) r.address else if (':' in r.address) "[${r.address}]:${r.port}" else "${r.address}:${r.port}" },
        h.onConnect.orEmpty(), h.forwardAgent,
    )

    companion object {
        val Saver = listSaver<More, Any>({ listOf(it.kept, it.onConnect, it.forwardAgent) + it.routes }, { More(it[0] as Boolean, it.drop(3).map { r -> r as String }, it[1] as String, it[2] as Boolean) })
    }
}

/** A paired host has an address of its own and no password: there's little to change. */
@Composable
fun TailscaleHostForm(host: Host, name: String, error: String? = null, onName: (String) -> Unit = {}, onSave: () -> Unit = {}, onDelete: () -> Unit = {}, onBack: () -> Unit = {}) {
    Page(
        "Edit ${host.label}", onBack, actions = { IconAction(R.drawable.ic_trash, "Remove this host", onClick = onDelete) },
        bottom = { PrimaryButton("Save", R.drawable.ic_save, Modifier.fillMaxWidth(), onClick = onSave) },
    ) {
        Field(name, onName, "Name", placeholder = host.tailnet?.name, error = error)
        Group {
            if (host.onTailnet) Item("Address in Tailscale", host.address, R.drawable.ic_waypoints)
            if (host.onLan) Item("Address in its network", host.tailnet?.lan, R.drawable.ic_wifi)
            Item("Paired", "This phone's key opens it. There is no password.", R.drawable.ic_link)
        }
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
    val jump: (String?) -> Unit = {},
    val daemon: (String) -> Unit = {},
    val more: (More) -> Unit = {},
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
    /** What [jump] can be. */
    ways: List<Option<String?>> = listOf(Option(null, "Directly")),
    more: More = More(),
    /** A code brought the host's key along: nobody has to compare it. */
    checked: Boolean = false,
) {
    val secret = remember { FocusRequester() }
    Page(
        if (old == null) "Add a host" else "Edit $old",
        onBack = act.back,
        actions = { if (old != null) IconAction(R.drawable.ic_trash, "Remove this host", onClick = act.delete) },
        bottom = {
            val save: @Composable (Modifier) -> Unit = { QuietButton("Save", R.drawable.ic_save, it, enabled = address.isNotBlank()) { act.save(false) } }
            val connect: @Composable (Modifier) -> Unit = { PrimaryButton("Save and connect", R.drawable.ic_plug, it, enabled = address.isNotBlank()) { act.save(true) } }
            // Here it's seen from everywhere in the form, whatever it's about.
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (error != null) Body(error, goatty.dangerTone.text.c)
                if (LocalWindow.current.low) {
                    save(Modifier.fillMaxWidth())
                    connect(Modifier.fillMaxWidth())
                } else Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp)) {
                    save(Modifier.weight(1f))
                    connect(Modifier.weight(1.7f))
                }
            }
        },
    ) {
        Field(
            address, act.address, "Address", Modifier.onFocusChanged { act.addressFocus(it.isFocused) },
            placeholder = "me@192.168.1.20", keyboard = PlainText,
        )
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Field(user, act.user, "User", Modifier.weight(1f), keyboard = PlainText)
            Field(port, act.port, "Port", Modifier.width(104.dp), keyboard = PlainText.copy(keyboardType = KeyboardType.Number))
        }
        Field(name, act.name, "Name (optional)", placeholder = address.ifBlank { null }, keyboard = KeyboardOptions(imeAction = ImeAction.Done), onNext = if (byKey) null else ({ secret.requestFocus() }))
        if (checked) Group { Item("The code has the host's key", "The app checks by itself that it's the right host.", R.drawable.ic_shield_check) }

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
            Secret(password, if (savedPassword) "New password" else "Password", Modifier.focusRequester(secret), hint = if (savedPassword) null else "Leave it empty to be asked each time.", onGo = { if (address.isNotBlank()) act.save(true) })
        }

        Group(Modifier.padding(top = 14.dp)) {
            Item("Advanced", icon = R.drawable.ic_sliders, onClick = act.advanced, trailing = {
                Glyph(if (advanced) R.drawable.ic_chevron_up else R.drawable.ic_chevron_down, if (advanced) "Hide" else "Show", 18.dp, goatty.faint.c, Modifier.padding(end = 6.dp))
            })
            if (advanced) {
                ChoiceRow("Connect through", ways, jump, R.drawable.ic_server, act.jump)
                SwitchItem("Keep terminals running", if (more.kept) "With goattyd on the host" else "They end with the connection", more.kept, R.drawable.ic_square_terminal) { act.more(more.copy(kept = it)) }
                if (!more.kept) SwitchItem("Lend SSH keys", "You confirm each use", more.forwardAgent, R.drawable.ic_key_round) { act.more(more.copy(forwardAgent = it)) }
                Inset {
                    if (more.kept) {
                        Field(daemon, act.daemon, "Path of goattyd", placeholder = "Found by itself", keyboard = PlainText, mono = true)
                    } else {
                        Field(more.onConnect, { act.more(more.copy(onConnect = it)) }, "Run on connect", placeholder = TMUX, hint = "In the first terminal. With tmux, what runs there stays.", keyboard = PlainText, mono = true)
                    }
                }
                Inset {
                    Text("Other addresses", color = goatty.text.c, style = MaterialTheme.typography.bodyLarge)
                    Body("For when the host has another one away from home. The app takes the one that answers.", goatty.muted.c)
                    more.routes.forEachIndexed { i, r ->
                        fun put(text: String?) = act.more(more.copy(routes = more.routes.toMutableList().apply { if (text == null) removeAt(i) else set(i, text) }))
                        Field(r, ::put, "Address ${i + 2}", placeholder = "box.example.com:2222", keyboard = PlainText, trailing = { IconAction(R.drawable.ic_x, "Remove this address") { put(null) } })
                    }
                    if (more.routes.size < 7) QuietButton("Add an address", R.drawable.ic_plus) { act.more(more.copy(routes = more.routes + "")) }
                }
            }
        }
    }
}

/** Fields in a group of rows. */
@Composable
private fun Inset(content: @Composable ColumnScope.() -> Unit) = Column(Modifier.fillMaxWidth().tile().padding(16.dp), Arrangement.spacedBy(12.dp), content = content)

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
