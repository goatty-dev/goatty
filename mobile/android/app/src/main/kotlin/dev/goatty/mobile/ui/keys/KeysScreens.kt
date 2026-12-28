package dev.goatty.mobile.ui.keys

import android.content.Context
import android.text.format.DateFormat
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.clearText
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.google.zxing.BarcodeFormat
import com.google.zxing.EncodeHintType
import com.google.zxing.common.BitMatrix
import com.google.zxing.qrcode.QRCodeWriter
import dev.goatty.mobile.R
import dev.goatty.mobile.core.KeyCertificate
import dev.goatty.mobile.core.KeyException
import dev.goatty.mobile.core.KeyHome
import dev.goatty.mobile.core.SshKey
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.core.fileName
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.ChoiceItem
import dev.goatty.mobile.ui.Code
import dev.goatty.mobile.ui.Empty
import dev.goatty.mobile.ui.Field
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.IconTile
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Leads
import dev.goatty.mobile.ui.LocalWindow
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.Pill
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.Secret
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.copy
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.PasswordText
import dev.goatty.mobile.ui.hosts.computers
import dev.goatty.mobile.ui.hosts.nameOf
import dev.goatty.mobile.ui.hosts.ways
import dev.goatty.mobile.ui.terminal.share
import dev.goatty.mobile.ui.ways.FromComputer
import dev.goatty.mobile.ui.ways.pasted
import dev.goatty.mobile.ui.ways.readText
import dev.goatty.mobile.ui.words

fun SshKey.icon() = if (home == KeyHome.HARDWARE) R.drawable.ic_shield_check else R.drawable.ic_key_round

fun KeyHome.words() = when (this) {
    KeyHome.HARDWARE -> "In secure hardware"
    KeyHome.VAULT -> "Encrypted on this phone"
}

@Composable
fun KeysScreen(state: AppState) {
    val keys by state.core.keys.collectAsStateWithLifecycle()
    var adding by remember { mutableStateOf<String?>(null) }
    KeysPage(keys, { state.back() }, { state.go(Screen.Key(it.id)) }, { adding = "create" }, { adding = "import" }, { state.go(Screen.KnownHosts) })
    when (adding) {
        "create" -> CreateKey(state) { adding = null }
        "import" -> ImportKey(state) { adding = null }
    }
}

@Composable
fun KeysPage(keys: List<SshKey>, onBack: () -> Unit = {}, onKey: (SshKey) -> Unit = {}, onCreate: () -> Unit = {}, onImport: () -> Unit = {}, onHostKeys: () -> Unit = {}) {
    Page(
        "SSH keys", onBack,
        bottom = {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                QuietButton("Import", R.drawable.ic_download, Modifier.weight(1f), onClick = onImport)
                PrimaryButton("New key", R.drawable.ic_plus, Modifier.weight(1f), onClick = onCreate)
            }
        },
    ) {
        if (keys.isEmpty()) {
            Empty(R.drawable.ic_key_round, "No keys yet", "Sign in to a host with its password once. Its page then offers to set up a key.")
        } else {
            Group {
                for (k in keys) {
                    Item(k.name, if (k.certificate == null) k.home.words() else "${k.home.words()}, with a certificate", leading = { IconTile(k.icon()) }, onClick = { onKey(k) }, trailing = { Leads() })
                }
            }
        }
        Group { Item("Host keys", "Which hosts you confirmed", R.drawable.ic_server, onClick = onHostKeys, trailing = { Leads() }) }
    }
}

@Composable
private fun CreateKey(state: AppState, close: () -> Unit) {
    var name by remember { mutableStateOf(android.os.Build.MODEL ?: "Phone") }
    var home by remember { mutableStateOf(KeyHome.HARDWARE) }
    var busy by remember { mutableStateOf(false) }
    Ask("New SSH key", if (busy) "Creating" else "Create", {
        busy = true
        state.run(
            { state.core.app.createKey(name, home).also { state.core.reread(Topic.KEYS) } },
            done = {
                close()
                state.go(Screen.Key(it.id))
            },
            failed = {
                busy = false
                state.say(it.words())
            },
        )
    }, close, enabled = !busy && name.isNotBlank()) {
        Field(name, { name = it }, "Name", hint = "Hosts see this name too.")
        Group {
            ChoiceItem("Secure hardware", "Safest. The key can't leave this phone.", home == KeyHome.HARDWARE) { home = KeyHome.HARDWARE }
            ChoiceItem("Encrypted storage", "For hosts that only take Ed25519.", home == KeyHome.VAULT) { home = KeyHome.VAULT }
        }
    }
}

/** Whether there's a private key in [text], also in PuTTY's format, which ends with this line. */
fun holdsPrivateKey(text: String) = "PRIVATE KEY-----" in text || "Private-MAC:" in text

/** The private key that was chosen. */
@Composable
fun PickedKey(from: String, onRemove: () -> Unit = {}) = Group {
    Item("Private key", from, R.drawable.ic_key_round, trailing = { IconAction(R.drawable.ic_x, "Choose another one", onClick = onRemove) })
}

@Composable
private fun ImportKey(state: AppState, close: () -> Unit) {
    val context = LocalContext.current
    var name by remember { mutableStateOf("") }
    // Neither of these is kept anywhere but in memory.
    var text by remember { mutableStateOf("") }
    val passphrase = remember { TextFieldState() }
    var from by remember { mutableStateOf("") }
    var needs by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    fun take(what: String, where: String) {
        text = what
        from = where
        needs = false
        error = null
        passphrase.clearText()
    }
    val file = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        state.run(
            { context.readText(uri, 64 * 1024) to context.fileName(uri) },
            done = { (key, called) ->
                take(key, "From ${called ?: "a file"}")
                if (name.isBlank()) name = called.orEmpty().removeSuffix(".pem").removeSuffix(".key").removeSuffix(".ppk")
            },
        )
    }
    Ask("Import a key", "Import", {
        state.run(
            {
                val label = name.ifBlank { "Imported key" }
                state.core.app.importKey(label, text, passphrase.text.toString().ifEmpty { null }).also { state.core.reread(Topic.KEYS) }
            },
            done = {
                close()
                state.say("${it.name} is saved")
            },
            failed = {
                // Asking for it the first time isn't an error.
                error = if (it is KeyException.NeedsPassphrase && !needs) null else it.words()
                if (it is KeyException.NeedsPassphrase) needs = true
            },
        )
    }, close, enabled = text.isNotBlank(), outside = false) {
        Field(name, { name = it }, "Name")
        if (holdsPrivateKey(text)) {
            // Nobody needs to see it, least of all over the user's shoulder.
            PickedKey(from) { take("", "") }
            if (!needs) error?.let { Body(it, goatty.dangerTone.text.c) }
        } else {
            Field(text, { if (holdsPrivateKey(it)) take(it, "Pasted") else take(it, "") }, "Private key", placeholder = "-----BEGIN OPENSSH PRIVATE KEY-----", lines = 4, mono = true, keyboard = PasswordText.copy(imeAction = androidx.compose.ui.text.input.ImeAction.Default), error = error)
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                QuietButton("Paste", R.drawable.ic_clipboard_paste) { take(context.pasted(secret = true), "Pasted") }
                QuietButton("Open file", R.drawable.ic_folder_open) { file.launch(arrayOf("*/*")) }
            }
        }
        if (needs) {
            Secret(passphrase, "Passphrase", hint = "This key is protected with one.", error = error)
        }
    }
}

@Composable
fun KeyScreen(state: AppState, id: String) {
    val keys by state.core.keys.collectAsStateWithLifecycle()
    val hosts by state.core.hosts.collectAsStateWithLifecycle()
    val context = LocalContext.current
    val key = keys.find { it.id == id }
    if (key == null) {
        LaunchedEffect(Unit) { state.back() }
        return
    }
    val users = hosts.computers().filter { h -> hosts.ways(h.host.id).any { it.host.key == id } }.map { hosts.nameOf(it.host) }
    var ask by remember { mutableStateOf<String?>(null) }
    KeyPage(
        key, users, { state.back() },
        onCopy = {
            context.copy(key.publicKey)
            state.say("Copied the public key")
        },
        onShare = { context.share(key.publicKey) }, onRename = { ask = "rename" }, onDelete = { ask = "delete" },
        onCertificate = { ask = if (it) "certificate" else "no certificate" },
    )
    when (ask) {
        "rename" -> {
            var name by remember { mutableStateOf(key.name) }
            Ask("Rename the key", "Rename", {
                ask = null
                state.run({
                    state.core.app.renameKey(id, name)
                    state.core.reread(Topic.KEYS)
                })
            }, { ask = null }, enabled = name.isNotBlank()) { Field(name, { name = it }, "Name") }
        }
        "certificate" -> AddCertificate(state, key) { ask = null }
        "no certificate" -> Ask("Remove the certificate?", "Remove", {
            ask = null
            state.run({
                state.core.app.removeCertificate(id)
                state.core.reread(Topic.KEYS)
            })
        }, { ask = null }, danger = true) { Body("The key stays. Hosts that only trust the certificate refuse it from then on.") }
        "delete" -> Ask("Delete ${key.name}?", "Delete", {
            ask = null
            state.run({
                state.core.app.deleteKey(id)
                state.core.reread(Topic.KEYS)
                state.core.reread(Topic.HOSTS)
            })
        }, { ask = null }, danger = true) {
            Body(if (users.isEmpty()) "This can't be undone." else "${users.joinToString()} will ask for a password again. This can't be undone.")
        }
    }
}

@Composable
fun KeyPage(
    key: SshKey,
    users: List<String>,
    onBack: () -> Unit = {},
    onCopy: () -> Unit = {},
    onShare: () -> Unit = {},
    onRename: () -> Unit = {},
    onDelete: () -> Unit = {},
    /** Add one, or take it away. */
    onCertificate: (add: Boolean) -> Unit = {},
) {
    Page(key.name, onBack, actions = {
        IconAction(R.drawable.ic_pencil, "Rename", onClick = onRename)
        IconAction(R.drawable.ic_trash, "Delete", onClick = onDelete)
    }) {
        Group {
            Item(key.home.words(), if (key.home == KeyHome.HARDWARE) "Can't be copied off this phone" else null, key.icon())
            Item("Used for", users.joinToString().ifEmpty { "No host yet" }, R.drawable.ic_server)
        }
        SectionTitle("Public key")
        Body("Not secret. Belongs in ~/.ssh/authorized_keys on the host.", goatty.muted.c)
        Code(key.publicKey)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            PrimaryButton("Copy", R.drawable.ic_copy, Modifier.weight(1f), onClick = onCopy)
            QuietButton("Share", R.drawable.ic_upload, Modifier.weight(1f), onClick = onShare)
        }
        SectionTitle("QR code")
        Qr(key.publicKey)
        SectionTitle("Fingerprint")
        Code(key.fingerprint)
        Certificate(key.certificate, onCertificate)
    }
}

/** What a certificate says, or what one is for. */
@Composable
private fun Certificate(c: KeyCertificate?, onChange: (add: Boolean) -> Unit) {
    SectionTitle("Certificate")
    if (c == null) {
        Body("Some companies sign keys instead of adding them to every host.", goatty.muted.c)
        QuietButton("Add a certificate", R.drawable.ic_badge_check) { onChange(true) }
        return
    }
    val dates = DateFormat.getMediumDateFormat(LocalContext.current)
    val now = System.currentTimeMillis() / 1000
    val (state, tone) = when {
        c.until?.let { it.toLong() < now } == true -> "Expired" to goatty.dangerTone
        c.from?.let { it.toLong() > now } == true -> "Not valid yet" to goatty.warningTone
        c.until?.let { it.toLong() < now + 24 * 3600 } == true -> "Ends in a day" to goatty.warningTone
        c.until?.let { it.toLong() < now + 7 * 24 * 3600 } == true -> "Ends soon" to goatty.warningTone
        else -> "Valid" to goatty.successTone
    }
    Group {
        Item(
            c.name.ifBlank { "Certificate" }, c.until?.let { "Until ${dates.format(it.toLong() * 1000)}" } ?: "Without an end", R.drawable.ic_badge_check,
            trailing = {
                Pill(state, tone)
                IconAction(R.drawable.ic_trash, "Remove the certificate") { onChange(false) }
            },
        )
        Item("Signs in as", c.users.joinToString().ifEmpty { "Any user" }, R.drawable.ic_user_round)
        Item("Signed by", c.signedBy, R.drawable.ic_shield_check, detailLines = 3)
    }
    QuietButton("Replace it", R.drawable.ic_refresh) { onChange(true) }
}

@Composable
private fun AddCertificate(state: AppState, key: SshKey, close: () -> Unit) {
    var text by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    Ask("Certificate for ${key.name}", "Add", {
        state.run(
            { state.core.app.addCertificate(key.id, text).also { state.core.reread(Topic.KEYS) } },
            done = {
                close()
                state.say("${key.name} has a certificate now")
            },
            failed = { error = it.words() },
        )
    }, close, enabled = text.isNotBlank(), outside = false) {
        Body("The file you got for the public key. Its name often ends in -cert.pub.", goatty.muted.c)
        Field(text, { text = it; error = null }, "Certificate", placeholder = "ssh-ed25519-cert-v01@openssh.com", lines = 4, mono = true, keyboard = PasswordText, error = error)
        FromComputer(state, narrow = true) {
            text = it.trim()
            error = null
        }
    }
}

@Composable
fun Qr(text: String, what: String = "The public key as a QR code") {
    val code: BitMatrix = remember(text) { QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, 0, 0, mapOf(EncodeHintType.MARGIN to 2)) }
    Box(Modifier.fillMaxWidth(), Alignment.Center) {
        Canvas(Modifier.widthIn(max = if (LocalWindow.current.low) 220.dp else 280.dp).fillMaxWidth().aspectRatio(1f).background(Color.White, MaterialTheme.shapes.medium).padding(4.dp).semantics { contentDescription = what }) {
            val cell = size.width / code.width
            for (y in 0 until code.height) for (x in 0 until code.width) {
                if (code.get(x, y)) drawRect(Color.Black, Offset(x * cell, y * cell), Size(cell + 0.5f, cell + 0.5f))
            }
        }
    }
}
