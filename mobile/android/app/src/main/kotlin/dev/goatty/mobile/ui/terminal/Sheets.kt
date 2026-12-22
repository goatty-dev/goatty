package dev.goatty.mobile.ui.terminal

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.webkit.MimeTypeMap
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.core.content.FileProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.InputMode
import dev.goatty.mobile.core.LinkTarget
import dev.goatty.mobile.core.PaneView
import dev.goatty.mobile.core.PasteWarning
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.core.joinLines
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.Code
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Line
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.copy
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.detail
import dev.goatty.mobile.ui.hosts.name
import dev.goatty.mobile.ui.hosts.nameOf
import dev.goatty.mobile.ui.hosts.shortPath
import dev.goatty.mobile.ui.hosts.size
import dev.goatty.mobile.ui.words
import java.io.File

@Composable
fun Sheets(term: TerminalState, pane: PaneView?, hosts: List<HostView>, panes: List<PaneView>) {
    val app = term.app
    when (val sheet = term.sheet) {
        null -> {}
        Sheet.Menu -> Bottom(term) {
            val settings by app.core.settings.collectAsStateWithLifecycle()
            TerminalMenu(
                pane, term.status?.selection == true, settings.fontSize, settings.inputMode, term.touchProgram,
                onAction = { name ->
                    // Text sizes and modes are tried out with the menu open.
                    if (name !in STAYS) term.closeSheet()
                    term.onAction(name)
                },
                onMode = { mode -> app.run({ app.core.change { it.copy(inputMode = mode) } }) },
                onTouch = {
                    term.touchProgram = it
                    term.closeSheet()
                },
                onClaim = {
                    term.pane?.claimSize()
                    term.closeSheet()
                },
                onDetach = { app.closePane(term.id, false) },
            )
        }
        Sheet.Sessions -> Bottom(term) {
            LaunchedEffect(Unit) { pane?.let { app.run({ app.core.app.refresh(it.hostId) }) } }
            Sessions(
                pane, hosts, panes,
                onPane = { app.go(Screen.Terminal(it)) },
                onOpen = { host, session -> app.openPane(host, session) },
                onNew = { host, cwd -> app.openPane(host, null, cwd) },
                onComputers = { app.go(Screen.Computers) },
                close = { term.closeSheet() },
            )
        }
        is Sheet.Link -> Bottom(term) { LinkSheet(term, sheet) }
        is Sheet.Paste -> PasteDialog(sheet, check = { term.pane?.pasteWarnings(it).orEmpty() }, onPaste = {
            term.closeSheet()
            term.paste(it, true)
        }, onDismiss = { term.closeSheet() })
        Sheet.End -> Ask(
            "Close “${pane?.title.orEmpty()}”?", "End it", danger = true, dismiss = "Keep it running",
            onConfirm = {
                term.closeSheet()
                app.closePane(term.id, true)
            },
            onDismiss = {
                term.closeSheet()
                app.closePane(term.id, false)
            },
        ) { Body("Ending stops the shell and everything in it. If you keep it running, you find it on the computer's page and on your other devices.") }
    }
}

private val STAYS = setOf("increase_font_size", "decrease_font_size", "reset_font_size")

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Bottom(term: TerminalState, content: @Composable ColumnScope.() -> Unit) {
    ModalBottomSheet(
        { term.closeSheet() }, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = goatty.dialog.c, contentColor = goatty.text.c, scrimColor = goatty.scrim.c,
    ) { Column(Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding().padding(bottom = 12.dp), content = content) }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TerminalMenu(
    pane: PaneView?,
    selection: Boolean,
    textSize: Float,
    mode: InputMode,
    touchProgram: Boolean,
    onAction: (String) -> Unit = {},
    onMode: (InputMode) -> Unit = {},
    onTouch: (Boolean) -> Unit = {},
    onClaim: () -> Unit = {},
    onDetach: () -> Unit = {},
) {
    Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp), Arrangement.spacedBy(8.dp)) {
        Big(R.drawable.ic_clipboard_paste, "Paste", Modifier.weight(1f)) { onAction("paste") }
        Big(R.drawable.ic_copy, "Copy", Modifier.weight(1f), selection) { onAction("copy") }
        Big(R.drawable.ic_text_cursor_input, "Select all", Modifier.weight(1f)) { onAction("select_all") }
        Big(R.drawable.ic_search, "Find", Modifier.weight(1f)) { onAction("find") }
    }
    if (pane?.watching == true) Item("Fit to phone", "Another device sizes this terminal now", R.drawable.ic_maximize_2, onClick = onClaim)
    Item("Last command's output", null, R.drawable.ic_file_text, onClick = { onAction("view_last_output") })
    Item("Write in the composer", null, R.drawable.ic_pencil, onClick = { onAction("composer") })
    Item("Previous command", null, R.drawable.ic_chevron_up, onClick = { onAction("previous_prompt") })
    if (pane?.lineEditing == true) {
        Line()
        Item("Put sudo in front", null, R.drawable.ic_shield, onClick = { onAction("toggle_sudo") })
        Item("Edit the command in \$EDITOR", null, R.drawable.ic_code, onClick = { onAction("edit_command_line") })
        Item("Copy the command", null, R.drawable.ic_copy, onClick = { onAction("copy_command_line") })
        Item("Clear the terminal", null, R.drawable.ic_eraser, onClick = { onAction("clear_screen") })
    }
    Line()
    Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 8.dp).heightIn(min = 52.dp), verticalAlignment = Alignment.CenterVertically) {
        Text("Text size", Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
        TextButton({ onAction("decrease_font_size") }) { Text("Smaller") }
        Text("${(textSize * 10).toInt() / 10f}".removeSuffix(".0"), style = MaterialTheme.typography.titleSmall)
        TextButton({ onAction("increase_font_size") }) { Text("Bigger") }
    }
    Pick("Typing", listOf("Keys", "Words", "Composer"), InputMode.entries.indexOf(mode)) { onMode(InputMode.entries[it]) }
    if (pane?.usesMouse == true) Pick("Touching", listOf("The program", "The text"), if (touchProgram) 0 else 1) { onTouch(it == 0) }
    Line()
    Item("Sessions", null, R.drawable.ic_list, onClick = { onAction("list_sessions") })
    Item("Leave, keep it running", null, R.drawable.ic_unlink, onClick = onDetach)
    Item("End the session…", null, R.drawable.ic_circle_x, onClick = { onAction("close_pane") })
    Item("Settings", null, R.drawable.ic_sliders, onClick = { onAction("open_settings") })
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Pick(title: String, choices: List<String>, chosen: Int, onPick: (Int) -> Unit) {
    Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 12.dp).heightIn(min = 52.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
        Text(title, softWrap = false, style = MaterialTheme.typography.bodyLarge)
        SingleChoiceSegmentedButtonRow(Modifier.weight(1f)) {
            choices.forEachIndexed { i, label ->
                SegmentedButton(i == chosen, { onPick(i) }, SegmentedButtonDefaults.itemShape(i, choices.size), icon = {}) {
                    Text(label, maxLines = 1, style = MaterialTheme.typography.labelMedium)
                }
            }
        }
    }
}

@Composable
private fun Big(icon: Int, label: String, modifier: Modifier, enabled: Boolean = true, onClick: () -> Unit) {
    Surface(onClick, modifier, enabled, MaterialTheme.shapes.medium, goatty.control.c) {
        Column(Modifier.padding(4.dp, 12.dp), Arrangement.spacedBy(6.dp), Alignment.CenterHorizontally) {
            Glyph(icon, null, 20.dp, if (enabled) goatty.text.c else goatty.faint.c)
            Text(label, color = if (enabled) goatty.text.c else goatty.faint.c, maxLines = 1, textAlign = TextAlign.Center, style = MaterialTheme.typography.labelMedium)
        }
    }
}

@Composable
fun Sessions(
    pane: PaneView?,
    hosts: List<HostView>,
    panes: List<PaneView>,
    onPane: (ULong) -> Unit = {},
    onOpen: (String, ULong) -> Unit = { _, _ -> },
    onNew: (String, String?) -> Unit = { _, _ -> },
    onComputers: () -> Unit = {},
    close: () -> Unit = {},
) {
    val here = hosts.find { it.host.id == pane?.hostId }
    for (h in listOfNotNull(here) + hosts.filter { it !== here && it.phase == Phase.Connected }) {
        SectionTitle(hosts.nameOf(h.host), Modifier.padding(horizontal = 12.dp))
        Item("New shell", null, R.drawable.ic_plus, onClick = {
            close()
            onNew(h.host.id, null)
        })
        if (h === here) pane?.cwd?.let { cwd ->
            Item("New shell in ${shortPath(cwd)}", null, R.drawable.ic_folder_open, onClick = {
                close()
                onNew(h.host.id, cwd)
            })
        }
        for (s in h.sessions.sortedByDescending { it.id }) {
            val open = panes.find { it.hostId == h.host.id && it.session == s.id }
            val shown = open != null && open.id == pane?.id
            Item(
                s.name(), if (shown) "Shown now" else s.detail(), R.drawable.ic_square_terminal, detailLines = 1,
                iconTint = if (open != null) goatty.accent.c else goatty.muted.c,
                onClick = {
                    close()
                    if (open != null) onPane(open.id) else onOpen(h.host.id, s.id)
                },
            )
        }
    }
    Line()
    Item("All computers", null, R.drawable.ic_monitor, onClick = {
        close()
        onComputers()
    })
}

@Composable
private fun LinkSheet(term: TerminalState, sheet: Sheet.Link) {
    val context = LocalContext.current
    val app = term.app
    var busy by remember { mutableStateOf(false) }
    val target = sheet.link.target
    val remote = target as? LinkTarget.Remote
    val save = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("*/*")) { to ->
        val from = remote?.path
        if (to == null || from == null) return@rememberLauncherForActivityResult
        busy = true
        app.run(
            {
                val file = File(term.pane!!.download(from))
                context.contentResolver.openOutputStream(to)!!.use { out -> file.inputStream().use { it.copyTo(out) } }
                file.delete()
            },
            done = {
                busy = false
                term.closeSheet()
                app.say("Saved")
            },
            failed = {
                busy = false
                app.say(it.words())
            },
        )
    }

    /** Fetch the file, then hand it to another app. */
    fun fetch(then: (File) -> Unit) {
        busy = true
        app.run(
            { File(term.pane!!.download(remote!!.path)) },
            done = {
                busy = false
                term.closeSheet()
                then(it)
            },
            failed = {
                busy = false
                app.say(it.words())
            },
        )
    }

    LinkContent(
        target, busy,
        onOpen = { url ->
            term.closeSheet()
            term.open(url)
        },
        onCopy = {
            context.copy(it)
            term.closeSheet()
        },
        onOpenFile = { fetch { f -> if (!context.view(f)) app.say("No app opens this kind of file. Share or save it instead.") } },
        onShareFile = { fetch { f -> context.send(f) } },
        onSaveFile = { save.launch(remote!!.path.substringAfterLast('/')) },
        onShell = { dir ->
            term.closeSheet()
            app.core.panes.value.find { it.id == term.id }?.let { app.openPane(it.hostId, null, dir) }
        },
        onType = {
            term.closeSheet()
            term.paste(quoted(it), false)
        },
    )
}

/** A path as one word for a shell. */
fun quoted(path: String): String =
    if (path.all { it.isLetterOrDigit() || it in "/._-+:@%," }) path else "'" + path.replace("'", "'\\''") + "'"

@Composable
fun LinkContent(
    target: LinkTarget,
    busy: Boolean = false,
    onOpen: (String) -> Unit = {},
    onCopy: (String) -> Unit = {},
    onOpenFile: () -> Unit = {},
    onShareFile: () -> Unit = {},
    onSaveFile: () -> Unit = {},
    onShell: (String) -> Unit = {},
    onType: (String) -> Unit = {},
) {
    Column(Modifier.padding(horizontal = 16.dp).fillMaxWidth(), Arrangement.spacedBy(8.dp)) {
        when (target) {
            is LinkTarget.Web -> {
                // The part that says whose page it is, on its own.
                Text(Uri.parse(target.url).host ?: "Link", style = MaterialTheme.typography.titleMedium)
                Code(target.url)
            }
            is LinkTarget.OtherApp -> {
                Text("Opens another app", style = MaterialTheme.typography.titleMedium)
                Code(target.url)
                Body("A program in the terminal wrote this link. Only open it if you expect it.", goatty.warningTone.text.c)
            }
            is LinkTarget.Remote -> {
                Text(target.path.trimEnd('/').substringAfterLast('/').ifEmpty { "/" }, style = MaterialTheme.typography.titleMedium)
                Body(
                    listOfNotNull(target.path, if (target.isDir) "Folder" else size(target.size), target.line?.let { "line $it" }).joinToString(" · "),
                    goatty.muted.c,
                )
            }
            is LinkTarget.Elsewhere -> {
                Text("A file on ${target.host}", style = MaterialTheme.typography.titleMedium)
                Code(target.path)
            }
        }
    }
    if (busy) {
        Row(Modifier.padding(16.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
            Spinner()
            Body("Getting the file…")
        }
        return
    }
    when (target) {
        is LinkTarget.Web -> {
            Item("Open", null, R.drawable.ic_external_link, onClick = { onOpen(target.url) })
            Item("Copy the address", null, R.drawable.ic_copy, onClick = { onCopy(target.url) })
        }
        is LinkTarget.OtherApp -> {
            Item("Copy the address", null, R.drawable.ic_copy, onClick = { onCopy(target.url) })
            Item("Open anyway", null, R.drawable.ic_external_link, onClick = { onOpen(target.url) })
        }
        is LinkTarget.Remote -> {
            if (target.isDir) {
                Item("New shell here", null, R.drawable.ic_square_terminal, onClick = { onShell(target.path) })
            } else if (target.canDownload) {
                Item("Open on this phone", null, R.drawable.ic_external_link, onClick = onOpenFile)
                Item("Save", null, R.drawable.ic_download, onClick = onSaveFile)
                Item("Share", null, R.drawable.ic_upload, onClick = onShareFile)
            }
            Item("Copy the path", null, R.drawable.ic_copy, onClick = { onCopy(target.path) })
            Item("Type the path", null, R.drawable.ic_text_cursor_input, onClick = { onType(target.path) })
        }
        is LinkTarget.Elsewhere -> Item("Copy the path", null, R.drawable.ic_copy, onClick = { onCopy(target.path) })
    }
}

private fun Context.shared(file: File): Pair<Uri, String> {
    val uri = FileProvider.getUriForFile(this, "$packageName.files", file)
    val type = MimeTypeMap.getSingleton().getMimeTypeFromExtension(file.extension.lowercase())
    return uri to (type ?: if (looksLikeText(file)) "text/plain" else "application/octet-stream")
}

private fun looksLikeText(file: File): Boolean {
    val head = ByteArray(4096)
    val n = file.inputStream().use { it.read(head) }
    return n <= 0 || (0 until n).none { head[it] == 0.toByte() }
}

private fun Context.view(file: File): Boolean = runCatching {
    val (uri, type) = shared(file)
    startActivity(Intent(Intent.ACTION_VIEW).setDataAndType(uri, type).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK))
}.isSuccess

private fun Context.send(file: File) {
    runCatching {
        val (uri, type) = shared(file)
        val send = Intent(Intent.ACTION_SEND).setType(type).putExtra(Intent.EXTRA_STREAM, uri).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        send.clipData = android.content.ClipData.newRawUri(null, uri)
        startActivity(Intent.createChooser(send, null).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }
}

fun PasteWarning.words(): String = when (this) {
    is PasteWarning.RunsCommands -> if (commands == 1u) "A command runs as soon as you paste." else "$commands commands run as soon as you paste."
    is PasteWarning.Multiline -> "It has $lines lines."
    is PasteWarning.ControlCharacters -> if (count == 1u) "It has a control character, which acts like a key." else "It has $count control characters, which act like keys."
    is PasteWarning.HiddenCharacters -> if (count == 1u) "It has a character you can't see." else "It has $count characters you can't see."
    PasteWarning.DownloadToShell -> "It downloads something and runs it."
    is PasteWarning.Large -> "It's large: ${bytes / 1024u} KB."
}

@Composable
fun PasteDialog(sheet: Sheet.Paste, check: (String) -> List<PasteWarning> = { sheet.warnings }, onPaste: (String) -> Unit = {}, onDismiss: () -> Unit = {}) {
    var text by remember(sheet) { mutableStateOf(sheet.text) }
    val joined = remember(sheet) { joinLines(sheet.text) }
    Ask("Paste this?", "Paste", { onPaste(text) }, onDismiss) {
        val warnings = remember(text) { if (text == sheet.text) sheet.warnings else check(text) }
        for (w in warnings) {
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                Glyph(R.drawable.ic_triangle_alert, null, 16.dp, goatty.warning.c)
                Body(w.words())
            }
        }
        val visible = remember(text) { visible(text.take(2_000)) }
        Surface(Modifier.fillMaxWidth(), MaterialTheme.shapes.small, goatty.inset.c, goatty.text.c) {
            Text(
                visible, Modifier.heightIn(max = 220.dp).verticalScroll(rememberScrollState()).padding(12.dp),
                fontFamily = dev.goatty.mobile.ui.Mono, style = MaterialTheme.typography.bodyMedium, overflow = TextOverflow.Clip,
            )
        }
        if (joined != sheet.text) {
            if (text == sheet.text) QuietButton("Join the lines") { text = joined } else QuietButton("Separate lines again") { text = sheet.text }
        }
    }
}

/** Shows what would hide: escape as ␛, a zero-width space as ⟨U+200B⟩. */
fun visible(text: String): String = buildString {
    text.codePoints().forEach { c ->
        when {
            c == '\n'.code || c == '\t'.code -> appendCodePoint(c)
            c < 0x20 -> appendCodePoint(0x2400 + c)
            c == 0x7f -> append('␡')
            Character.getType(c) == Character.FORMAT.toInt() || Character.getType(c) == Character.CONTROL.toInt() -> append("⟨U+%04X⟩".format(c))
            else -> appendCodePoint(c)
        }
    }
}
