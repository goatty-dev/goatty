package dev.goatty.mobile.ui.ways

import android.content.Context
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.Checkbox
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.CoreException
import dev.goatty.mobile.core.FoundHost
import dev.goatty.mobile.core.FoundHosts
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.ImportedHostKeys
import dev.goatty.mobile.core.KeyChoice
import dev.goatty.mobile.core.KnownHostKey
import dev.goatty.mobile.core.SshKey
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.core.Way
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.ChoiceRow
import dev.goatty.mobile.ui.Code
import dev.goatty.mobile.ui.Empty
import dev.goatty.mobile.ui.Field
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Notice
import dev.goatty.mobile.ui.Option
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.Pill
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.PlainText
import dev.goatty.mobile.ui.hosts.nameOf
import dev.goatty.mobile.ui.terminal.share
import dev.goatty.mobile.ui.tile
import dev.goatty.mobile.ui.words
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** A text file the user picked. None of these is longer than [most]. */
fun Context.readText(uri: Uri, most: Int = 1024 * 1024): String = contentResolver.openInputStream(uri)!!.use { input ->
    val bytes = ByteArray(most + 1)
    var n = 0
    while (n < bytes.size) {
        val r = input.read(bytes, n, bytes.size - n)
        if (r < 0) break
        n += r
    }
    if (n > most) throw CoreException.Failed("This file is too large to be the right one.")
    bytes.decodeToString(0, n)
}

/** Two ways for a file from a computer to get here. */
@Composable
fun FromComputer(state: AppState, narrow: Boolean = false, onText: (String) -> Unit) {
    val context = LocalContext.current
    val file = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) state.run({ context.readText(uri) }, done = onText)
    }
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        QuietButton("Paste", R.drawable.ic_clipboard_paste, Modifier.weight(1f)) { onText(context.pasted()) }
        if (narrow) QuietButton("Open", R.drawable.ic_folder_open, Modifier.weight(1f)) { file.launch(arrayOf("*/*")) }
        else PrimaryButton("Open file", R.drawable.ic_folder_open, Modifier.weight(1f)) { file.launch(arrayOf("*/*")) }
    }
}

// ---- ~/.ssh/config ----

@Composable
fun ImportScreen(state: AppState) {
    val keys by state.core.keys.collectAsStateWithLifecycle()
    // A file can be long, and it's quick to open again: nothing for the saved state.
    var text by remember { mutableStateOf("") }
    var found by remember { mutableStateOf<FoundHosts?>(null) }
    var picked by remember { mutableStateOf(emptySet<String>()) }
    var chosen by remember { mutableStateOf(emptyMap<String, String>()) }
    var user by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    LaunchedEffect(found) {
        val files = found?.hosts.orEmpty().mapNotNull { it.keyFile }.distinct()
        chosen = withContext(Dispatchers.IO) { files.mapNotNull { f -> state.core.app.guessKey(f)?.let { f to it } }.toMap() }
    }
    ImportPage(
        found, picked, keys, chosen, user, error, busy,
        onBack = { if (found != null) found = null else state.back() },
        onPick = { name, on -> picked = if (on) picked + name else picked - name },
        onUser = {
            user = it
            error = null
        },
        onKey = { file, key -> chosen = if (key == null) chosen - file else chosen + (file to key) },
        onAdd = {
            val choices = chosen.map { (file, key) -> KeyChoice(file, key) }
            busy = true
            state.run(
                { state.core.app.importHosts(text, picked.toList(), user, choices).also { state.core.reread(Topic.HOSTS) } },
                done = {
                    state.say(if (it.size == 1) "Added 1 host" else "Added ${it.size} hosts")
                    state.toHosts()
                },
                failed = {
                    busy = false
                    error = it.words()
                },
            )
        },
        source = {
            FromComputer(state) { t ->
                state.run({ state.core.app.readSshConfig(t) }, done = {
                    if (it.hosts.isEmpty()) {
                        error = "There are no hosts in this file."
                    } else {
                        text = t
                        error = null
                        picked = it.hosts.filter { h -> !h.known }.map { h -> h.alias }.toSet()
                        found = it
                    }
                }, failed = { error = it.words() })
            }
        },
    )
}

@Composable
fun ImportPage(
    found: FoundHosts?,
    picked: Set<String> = emptySet(),
    keys: List<SshKey> = emptyList(),
    /** Which key stands for which file. */
    chosen: Map<String, String> = emptyMap(),
    user: String = "",
    error: String? = null,
    busy: Boolean = false,
    onBack: () -> Unit = {},
    onPick: (String, Boolean) -> Unit = { _, _ -> },
    onUser: (String) -> Unit = {},
    onKey: (file: String, key: String?) -> Unit = { _, _ -> },
    onAdd: () -> Unit = {},
    source: @Composable () -> Unit = {},
) {
    if (found == null) {
        Page("Import hosts", onBack, bottom = source) {
            Empty(R.drawable.ic_laptop, "Bring your SSH config", "The computer you usually connect from has your hosts in this file:")
            Code("~/.ssh/config")
            Body("Send the file to this phone, or copy its text. It has no passwords or keys in it.", goatty.muted.c)
            if (error != null) Body(error, goatty.dangerTone.text.c)
        }
        return
    }
    val taken = found.hosts.filter { it.alias in picked }
    val files = taken.mapNotNull { it.keyFile }.distinct()
    Page(
        "Import hosts", onBack,
        bottom = if (found.hosts.all { it.known }) null else {
            {
                PrimaryButton(if (picked.isEmpty()) "Choose hosts to add" else if (picked.size == 1) "Add 1 host" else "Add ${picked.size} hosts", R.drawable.ic_plus.takeIf { picked.isNotEmpty() }, Modifier.fillMaxWidth(), enabled = picked.isNotEmpty(), busy = busy, onClick = onAdd)
            }
        },
    ) {
        if (found.hosts.all { it.known }) Body("You already have all of these.", goatty.muted.c)
        Group { for (h in found.hosts) FoundRow(h, h.alias in picked) { onPick(h.alias, it) } }
        if (taken.any { it.needsUser }) {
            Field(user, onUser, "User on hosts that don't name one", error = error, keyboard = PlainText)
        } else if (error != null) {
            Body(error, goatty.dangerTone.text.c)
        }
        if (files.isNotEmpty()) {
            SectionTitle("Their keys")
            Body(if (keys.isEmpty()) "The file only names keys. Import them under SSH keys, or sign in with passwords." else "The file only names keys. Choose the one on this phone.", goatty.muted.c)
            if (keys.isNotEmpty()) Group {
                val options = listOf(Option<String?>(null, "None", "Asks for a password")) + keys.map { Option(it.id, it.name) }
                for (f in files) ChoiceRow(f, options, chosen[f], R.drawable.ic_file_key) { onKey(f, it) }
            }
        }
        if (found.includes.isNotEmpty()) {
            Notice(goatty.accentTone, "It includes other files", "Hosts in them aren't listed here. Import them one by one:\n" + found.includes.joinToString("\n"), R.drawable.ic_file_text)
        }
        if (found.conditions > 0u) Body("Parts of the file only count under conditions (Match). Those were left out.", goatty.muted.c)
    }
}

@Composable
private fun FoundRow(h: FoundHost, on: Boolean, onChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().tile().then(if (h.known) Modifier else Modifier.toggleable(on, role = Role.Checkbox, onValueChange = onChange)).heightIn(min = 60.dp).padding(start = 8.dp, end = 16.dp, top = 8.dp, bottom = 8.dp),
        Arrangement.spacedBy(8.dp), Alignment.CenterVertically,
    ) {
        // There's nothing to choose about one that's here already.
        if (h.known) Glyph(R.drawable.ic_check, null, 20.dp, goatty.faint.c, Modifier.padding(10.dp)) else Checkbox(on, null, Modifier.padding(8.dp))
        androidx.compose.foundation.layout.Column(Modifier.weight(1f), Arrangement.spacedBy(3.dp)) {
            Text(h.alias, color = if (h.known) goatty.muted.c else goatty.text.c, style = MaterialTheme.typography.bodyLarge)
            val way = (h.user?.let { "$it@" } ?: "") + h.address + if (h.port.toInt() == 22) "" else ":${h.port}"
            Text(if (h.jumps.isEmpty()) way else "$way through ${h.jumps.joinToString(", ")}", color = goatty.muted.c, style = MaterialTheme.typography.bodyMedium)
            h.command?.let { Text("Runs on connect: $it", color = goatty.muted.c, style = MaterialTheme.typography.bodySmall) }
            if (h.forwardAgent) Text("May ask to use your SSH keys", color = goatty.muted.c, style = MaterialTheme.typography.bodySmall)
            if (h.ignored.isNotEmpty()) Text("Without ${h.ignored.joinToString(", ")}", color = goatty.faint.c, style = MaterialTheme.typography.bodySmall)
        }
        if (h.known) Pill("Added")
    }
}

// ---- known_hosts ----

@Composable
fun KnownHostsScreen(state: AppState) {
    val context = LocalContext.current
    var version by remember { mutableStateOf(0) }
    val known by produceState<List<KnownHostKey>?>(null, version) { value = withContext(Dispatchers.IO) { state.core.app.knownHosts() } }
    var adding by remember { mutableStateOf(false) }
    var added by remember { mutableStateOf<ImportedHostKeys?>(null) }
    var forget by remember { mutableStateOf<KnownHostKey?>(null) }
    val hosts by state.core.hosts.collectAsStateWithLifecycle()
    KnownHostsPage(
        known, { state.back() }, { adding = true },
        onExport = { state.run({ state.core.app.exportKnownHosts() }, done = { context.share(it) }) },
        onForget = { forget = it }, names = remember(hosts) { hosts.namesOfKeys() },
    )
    forget?.let { k ->
        Ask("Forget this host key?", "Forget", {
            forget = null
            state.run({ state.core.app.removeKnownHost(k) }, done = { version++ })
        }, { forget = null }, danger = true) {
            Code(listOfNotNull(hosts.namesOfKeys().of(k), knownName(k.host), k.fingerprint).joinToString("\n"))
            Body("The next time you connect there, the app asks you to compare its key again.")
        }
    }
    if (adding) Ask("Import host keys", null, {}, { adding = false }) {
        Body("Hosts you confirmed on a computer won't be asked about here again. They are in this file:")
        Code("~/.ssh/known_hosts")
        FromComputer(state, narrow = true) { text ->
            adding = false
            state.run({ state.core.app.importKnownHosts(text) }, done = {
                added = it
                version++
            })
        }
    }
    added?.let { i -> ImportedDialog(i) { added = null } }
}

@Composable
fun ImportedDialog(i: ImportedHostKeys, onDismiss: () -> Unit = {}) = Ask(
    when (i.added) {
        0u -> "Nothing new"
        1u -> "Added 1 host key"
        else -> "Added ${i.added} host keys"
    },
    "Done", onDismiss, onDismiss, choice = false,
) {
    if (i.known > 0u) Body(if (i.known == 1u) "1 was here already." else "${i.known} were here already.")
    if (i.skipped > 0u) Body(if (i.skipped == 1u) "1 line couldn't be read." else "${i.skipped} lines couldn't be read.")
    if (i.conflicts.isNotEmpty()) {
        Body("These have another key on this phone, which stays:", goatty.warningTone.text.c)
        for (c in i.conflicts) Code("${knownName(c.host)}\n${c.fingerprint}")
    }
    if (i.added == 0u && i.known == 0u && i.skipped == 0u && i.conflicts.isEmpty()) Body("There are no host keys in this text.")
}

/** A host's name in a `known_hosts` file: "[box]:2222" with a port, and hashed so that nobody reads from it where one connects to. */
fun knownName(hosts: String) = hosts.split(',').joinToString("\n") { if (it.startsWith("|1|")) "Hidden name" else it.replace(Regex("""^\[(.*)]:(\d+)$"""), "$1, port $2") }

/** What a `known_hosts` file calls each host, and what it's called here: several can be the same computer. */
fun List<HostView>.namesOfKeys(): Map<String, String> = map { it.host }.filter { it.way != Way.TAILSCALE }
    .groupBy { h -> if (h.port.toInt() == 22) h.address.lowercase() else "[${h.address.lowercase()}]:${h.port}" }
    .filterValues { all -> all.any { it.name.isNotBlank() } }
    .mapValues { (_, all) -> all.joinToString(", ") { nameOf(it) } }

private fun Map<String, String>.of(k: KnownHostKey) = k.host.split(',').firstNotNullOfOrNull(::get)

@Composable
fun KnownHostsPage(known: List<KnownHostKey>?, onBack: () -> Unit = {}, onImport: () -> Unit = {}, onExport: () -> Unit = {}, onForget: (KnownHostKey) -> Unit = {}, /** The saved hosts by what the file calls them. */ names: Map<String, String> = emptyMap()) {
    Page("Host keys", onBack, bottom = {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            QuietButton("Import", R.drawable.ic_download, Modifier.weight(1f), onClick = onImport)
            QuietButton("Export", R.drawable.ic_upload, Modifier.weight(1f), enabled = !known.isNullOrEmpty(), onClick = onExport)
        }
    }) {
        if (known == null) return@Page
        if (known.isEmpty()) {
            Empty(R.drawable.ic_shield_check, "No host keys yet", "When you confirm a host for the first time, its key is kept here.")
            return@Page
        }
        Body("By these the app knows that a host is still the same one.", goatty.muted.c)
        Group {
            for (k in known) {
                val name = names.of(k)
                Item(name ?: knownName(k.host), listOfNotNull(if (name != null) knownName(k.host) else null, k.algorithm.removePrefix("ssh-"), k.fingerprint).joinToString("\n"), detailLines = 4, trailing = {
                    IconAction(R.drawable.ic_trash, "Forget the key of ${name ?: knownName(k.host)}") { onForget(k) }
                })
            }
        }
    }
}
