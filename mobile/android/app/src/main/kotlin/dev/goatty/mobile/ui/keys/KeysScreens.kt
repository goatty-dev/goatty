package dev.goatty.mobile.ui.keys

import android.content.ClipboardManager
import android.content.Context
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
import dev.goatty.mobile.core.KeyException
import dev.goatty.mobile.core.KeyHome
import dev.goatty.mobile.core.SshKey
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.Card
import dev.goatty.mobile.ui.ChoiceItem
import dev.goatty.mobile.ui.Code
import dev.goatty.mobile.ui.Field
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Line
import dev.goatty.mobile.ui.Notice
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.Secret
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.copy
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.PasswordText
import dev.goatty.mobile.ui.hosts.label
import dev.goatty.mobile.ui.terminal.share
import dev.goatty.mobile.ui.words

fun KeyHome.words() = when (this) {
    KeyHome.HARDWARE -> "In this phone's secure hardware"
    KeyHome.VAULT -> "Encrypted on this phone"
}

@Composable
fun KeysScreen(state: AppState) {
    val keys by state.core.keys.collectAsStateWithLifecycle()
    var adding by remember { mutableStateOf<String?>(null) }
    KeysPage(keys, { state.back() }, { state.go(Screen.Key(it.id)) }, { adding = "create" }, { adding = "import" })
    when (adding) {
        "create" -> CreateKey(state) { adding = null }
        "import" -> ImportKey(state) { adding = null }
    }
}

@Composable
fun KeysPage(keys: List<SshKey>, onBack: () -> Unit = {}, onKey: (SshKey) -> Unit = {}, onCreate: () -> Unit = {}, onImport: () -> Unit = {}) {
    Page(
        "SSH keys", onBack,
        bottom = {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                QuietButton("Import a key", Modifier.weight(1f), onClick = onImport)
                PrimaryButton("New key", Modifier.weight(1f), onClick = onCreate)
            }
        },
    ) {
        if (keys.isEmpty()) {
            Notice(
                goatty.accentTone, "No keys yet",
                "The easiest way: connect to a computer with its password once, then tap “Set up a key for me” there. Or make a key here and copy its public half to the computer yourself.",
                R.drawable.ic_key_round,
            )
        } else {
            Card {
                keys.forEachIndexed { i, k ->
                    if (i > 0) Line()
                    Item(
                        k.name, "${k.algorithm.removePrefix("ssh-")} · ${k.home.words()}", if (k.home == KeyHome.HARDWARE) R.drawable.ic_shield_check else R.drawable.ic_key_round,
                        onClick = { onKey(k) },
                    )
                }
            }
        }
    }
}

@Composable
private fun CreateKey(state: AppState, close: () -> Unit) {
    var name by remember { mutableStateOf(android.os.Build.MODEL ?: "Phone") }
    var home by remember { mutableStateOf(KeyHome.HARDWARE) }
    var busy by remember { mutableStateOf(false) }
    Ask("New SSH key", if (busy) "Making it…" else "Create", {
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
        Field(name, { name = it }, "Name", hint = "Also written into the public key.")
        ChoiceItem("Secure hardware", "The key can't leave this phone, not even by copying the phone's storage. ECDSA P-256.", home == KeyHome.HARDWARE) { home = KeyHome.HARDWARE }
        ChoiceItem("Encrypted storage", "Ed25519, for servers that don't take ECDSA.", home == KeyHome.VAULT) { home = KeyHome.VAULT }
    }
}

@Composable
private fun ImportKey(state: AppState, close: () -> Unit) {
    val context = LocalContext.current
    var name by remember { mutableStateOf("") }
    // Neither of these is kept anywhere but in memory.
    var text by remember { mutableStateOf("") }
    val passphrase = remember { TextFieldState() }
    var needs by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val file = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        state.run(
            {
                context.contentResolver.openInputStream(uri)!!.use { input ->
                    val head = ByteArray(64 * 1024)
                    var n = 0
                    while (n < head.size) {
                        val r = input.read(head, n, head.size - n)
                        if (r < 0) break
                        n += r
                    }
                    head.decodeToString(0, n)
                }
            },
            done = {
                text = it
                error = null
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
                state.say("“${it.name}” is saved, encrypted on this phone.")
            },
            failed = {
                if (it is KeyException.NeedsPassphrase) needs = true
                error = it.words()
            },
        )
    }, close, enabled = text.isNotBlank(), outside = false) {
        Field(name, { name = it }, "Name")
        Field(
            text, { text = it; error = null }, "Private key", placeholder = "-----BEGIN OPENSSH PRIVATE KEY-----", lines = 4, mono = true,
            keyboard = PasswordText.copy(imeAction = androidx.compose.ui.text.input.ImeAction.Default), error = error.takeIf { !needs },
        )
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            QuietButton("Paste") {
                val clip = context.getSystemService(ClipboardManager::class.java).primaryClip
                text = clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString().orEmpty()
                error = null
            }
            QuietButton("Open a file") { file.launch(arrayOf("*/*")) }
        }
        if (needs) {
            Secret(passphrase, "Passphrase", error = error)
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
    val users = hosts.filter { it.host.key == id }.map { it.host.label }
    var ask by remember { mutableStateOf<String?>(null) }
    KeyPage(
        key, users, { state.back() },
        onCopy = {
            context.copy(key.publicKey)
            state.say("Copied the public key")
        },
        onShare = { context.share(key.publicKey) }, onRename = { ask = "rename" }, onDelete = { ask = "delete" },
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
        "delete" -> Ask("Delete “${key.name}”?", "Delete", {
            ask = null
            state.run({
                state.core.app.deleteKey(id)
                state.core.reread(Topic.KEYS)
                state.core.reread(Topic.HOSTS)
            })
        }, { ask = null }, danger = true) {
            Body("It can't be brought back." + if (users.isEmpty()) "" else " ${users.joinToString()} will ask for a password again.")
            Body("Its public half stays in ~/.ssh/authorized_keys on your computers until you remove it there.", goatty.muted.c)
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
) {
    Page(key.name, onBack, actions = {
        IconAction(R.drawable.ic_pencil, "Rename", onClick = onRename)
        IconAction(R.drawable.ic_trash, "Delete", onClick = onDelete)
    }) {
        Card {
            Item(key.home.words(), if (key.home == KeyHome.HARDWARE) "It can't be copied off this phone." else null, R.drawable.ic_shield_check)
            Line()
            Item("Used for", users.joinToString().ifEmpty { "No computer yet" }, R.drawable.ic_monitor)
        }
        SectionTitle("Public key")
        Body("Add this line to ~/.ssh/authorized_keys on a computer. It isn't secret.", goatty.muted.c)
        Code(key.publicKey)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            PrimaryButton("Copy", onClick = onCopy)
            QuietButton("Share", onClick = onShare)
        }
        SectionTitle("As a QR code")
        Qr(key.publicKey)
        SectionTitle("Fingerprint")
        Code(key.fingerprint)
    }
}

@Composable
private fun Qr(text: String) {
    val code: BitMatrix = remember(text) { QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, 0, 0, mapOf(EncodeHintType.MARGIN to 2)) }
    Box(Modifier.fillMaxWidth(), Alignment.Center) {
        Canvas(Modifier.widthIn(max = 280.dp).fillMaxWidth().aspectRatio(1f).background(Color.White).padding(4.dp).semantics { contentDescription = "The public key as a QR code" }) {
            val cell = size.width / code.width
            for (y in 0 until code.height) for (x in 0 until code.width) {
                if (code.get(x, y)) drawRect(Color.Black, Offset(x * cell, y * cell), Size(cell + 0.5f, cell + 0.5f))
            }
        }
    }
}
