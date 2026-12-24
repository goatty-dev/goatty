package dev.goatty.mobile.ui.setup

import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import dev.goatty.mobile.core.readUpTo
import dev.goatty.mobile.ui.AppState

private const val MOST = 4 * 1024 * 1024

/** Lets the user pick a file of the phone, and reads it. */
@Composable
fun rememberOpenText(state: AppState, then: (name: String, text: String) -> Unit): () -> Unit {
    val context = LocalContext.current
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { from ->
        if (from == null) return@rememberLauncherForActivityResult
        state.run({
            val files = context.contentResolver
            val name = files.query(from, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { if (it.moveToFirst()) it.getString(0) else null }.orEmpty()
            val bytes = files.openInputStream(from)!!.use { it.readUpTo(MOST + 1) }
            check(bytes.size <= MOST) { "This file is too large." }
            name to bytes.decodeToString()
        }, { (name, text) -> then(name, text) })
    }
    return { runCatching { pick.launch(arrayOf("*/*")) }.onFailure { state.say("This phone has no app for files.") } }
}

/** Saves a text where the user wants it. */
@Composable
fun rememberSaveText(state: AppState): (name: String, text: String) -> Unit {
    val context = LocalContext.current
    var waiting by remember { mutableStateOf("") }
    val save = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/octet-stream")) { to ->
        if (to != null) state.run({ context.contentResolver.openOutputStream(to, "wt")!!.use { it.write(waiting.encodeToByteArray()) } }, { state.say("Saved") })
    }
    return { name, text ->
        waiting = text
        runCatching { save.launch(name) }.onFailure { state.say("This phone has no app for files.") }
    }
}
