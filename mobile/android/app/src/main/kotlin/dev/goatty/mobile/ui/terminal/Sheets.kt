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
import androidx.compose.material3.SheetValue
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.rememberBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Velocity
import androidx.compose.ui.unit.dp
import androidx.core.content.FileProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.LinkTarget
import dev.goatty.mobile.core.PaneView
import dev.goatty.mobile.core.PasteWarning
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.core.joinLines
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.Code
import dev.goatty.mobile.ui.Fact
import dev.goatty.mobile.ui.Facts
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Leads
import dev.goatty.mobile.ui.Pill
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.Stepper
import dev.goatty.mobile.ui.SwitchItem
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.copy
import dev.goatty.mobile.ui.goatty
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
                pane, hosts.find { it.host.id == pane?.hostId }?.let { hosts.nameOf(it.host) }, term.status?.selection == true, settings.fontSize, term.touchProgram,
                onAction = { name ->
                    // Text sizes are tried out with the menu open.
                    if (name !in STAYS) term.closeSheet()
                    term.onAction(name)
                },
                onTouch = { term.touchProgram = it },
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
                onHosts = { app.goTo(Screen.Hosts) },
                close = { term.closeSheet() },
            )
        }
        is Sheet.Link -> Bottom(term) { LinkSheet(term, sheet) }
        is Sheet.Paste -> PasteDialog(sheet, check = { term.pane?.pasteWarnings(it).orEmpty() }, onPaste = {
            term.closeSheet()
            term.paste(it, true)
        }, onDismiss = { term.closeSheet() })
        Sheet.End -> Ask(
            "End ${pane?.title.orEmpty()}?", "End", danger = true, dismiss = "Keep it running",
            onConfirm = {
                term.closeSheet()
                app.closePane(term.id, true)
            },
            onDismiss = {
                term.closeSheet()
                app.closePane(term.id, false)
            },
        ) { Body("Everything running in it stops. If you keep it running, you find it again under Home.") }
    }
}

private val STAYS = setOf("increase_font_size", "decrease_font_size", "reset_font_size")

/**
 * A sheet over the terminal. It's only as high as it needs to be. If it still
 * has to scroll, a finger on its rows only scrolls, and the sheet itself moves
 * by its handle: both at once fight over every pixel, which flickers.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Bottom(term: TerminalState, content: @Composable ColumnScope.() -> Unit) {
    val scroll = rememberScrollState()
    val keep = remember(scroll) { KeepScrolling { scroll.maxValue > 0 } }
    val room = LocalWindowInfo.current.containerSize.height
    ModalBottomSheet(
        { term.closeSheet() }, sheetState = rememberBottomSheetState(SheetValue.Hidden, setOf(SheetValue.Hidden, SheetValue.Expanded)),
        containerColor = goatty.dialog.c, contentColor = goatty.text.c, scrimColor = goatty.scrim.c,
    ) {
        Column(
            Modifier.heightIn(max = with(LocalDensity.current) { (room * 0.72f).toDp() }).nestedScroll(keep).verticalScroll(scroll)
                .navigationBarsPadding().padding(bottom = 12.dp),
            content = content,
        )
    }
}

/** Keeps what a list doesn't use of a scroll from whoever is around it. */
internal class KeepScrolling(private val on: () -> Boolean) : NestedScrollConnection {
    override fun onPostScroll(consumed: Offset, available: Offset, source: NestedScrollSource) = if (on()) available else Offset.Zero
    override suspend fun onPostFling(consumed: Velocity, available: Velocity) = if (on()) available else Velocity.Zero
}

/**
 * What a thumb can't do otherwise. Jumping between commands is next to the way
 * down while scrolled up, changing the typed command is the composer's job,
 * and how typing works is a setting.
 */
@Composable
fun TerminalMenu(
    pane: PaneView?,
    host: String?,
    selection: Boolean,
    textSize: Float,
    touchProgram: Boolean,
    onAction: (String) -> Unit = {},
    onTouch: (Boolean) -> Unit = {},
    onClaim: () -> Unit = {},
    onDetach: () -> Unit = {},
) {
    Row(Modifier.fillMaxWidth().padding(start = 20.dp, end = 8.dp, bottom = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f), Arrangement.spacedBy(3.dp)) {
            Text(pane?.title?.ifBlank { null } ?: pane?.process ?: "Shell", style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Facts {
                if (host != null) Fact(R.drawable.ic_server, host)
                pane?.cwd?.let { Fact(R.drawable.ic_folder_open, shortPath(it)) }
            }
        }
        IconAction(R.drawable.ic_sliders, "Settings") { onAction("open_settings") }
    }
    Column(Modifier.padding(horizontal = 12.dp), Arrangement.spacedBy(12.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Big(R.drawable.ic_clipboard_paste, "Paste", Modifier.weight(1f)) { onAction("paste") }
            if (selection) Big(R.drawable.ic_copy, "Copy", Modifier.weight(1f)) { onAction("copy") }
            else Big(R.drawable.ic_copy, "Copy output", Modifier.weight(1f)) { onAction("copy_last_output") }
            Big(R.drawable.ic_search, "Find", Modifier.weight(1f)) { onAction("find") }
            Big(R.drawable.ic_pencil, "Compose", Modifier.weight(1f)) { onAction("composer") }
        }
        if (pane?.watching == true) {
            Group { Item("Fit to phone", "Another device sets the size now", R.drawable.ic_maximize_2, onClick = onClaim) }
        }
        Group {
            Item("Text size", icon = R.drawable.ic_case_sensitive, trailing = {
                Stepper("${(textSize * 10).toInt() / 10f}".removeSuffix(".0"), "Smaller text", "Bigger text", { onAction("decrease_font_size") }, { onAction("increase_font_size") })
            })
            if (pane?.usesMouse == true) SwitchItem("Touch controls the program", "Off: touch scrolls and selects", touchProgram, R.drawable.ic_hand, onTouch)
            Item("Read last output", "Full screen, with search", R.drawable.ic_file_text, onClick = { onAction("view_last_output") })
        }
        if (pane?.lineEditing == true) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                QuietButton("Add sudo", R.drawable.ic_shield, Modifier.weight(1f)) { onAction("toggle_sudo") }
                QuietButton("Clear screen", R.drawable.ic_eraser, Modifier.weight(1f)) { onAction("clear_screen") }
            }
        }
        Group {
            Item("Switch session", icon = R.drawable.ic_list, onClick = { onAction("list_sessions") })
            Item("Close tab", "Keeps running on the host", R.drawable.ic_x, onClick = onDetach)
            Item("End session", icon = R.drawable.ic_circle_x, iconTint = goatty.dangerTone.text.c, titleColor = goatty.dangerTone.text.c, onClick = { onAction("close_pane") })
        }
    }
}

@Composable
private fun Big(icon: Int, label: String, modifier: Modifier, onClick: () -> Unit) {
    Surface(onClick, modifier, shape = MaterialTheme.shapes.medium, color = goatty.control.c) {
        Column(Modifier.padding(4.dp, 14.dp), Arrangement.spacedBy(8.dp), Alignment.CenterHorizontally) {
            Glyph(icon, null, 21.dp, goatty.text.c)
            Text(label, color = goatty.text.c, maxLines = 1, textAlign = TextAlign.Center, style = MaterialTheme.typography.labelMedium)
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
    onHosts: () -> Unit = {},
    close: () -> Unit = {},
) {
    val here = hosts.find { it.host.id == pane?.hostId }
    Column(Modifier.padding(horizontal = 12.dp), Arrangement.spacedBy(12.dp)) {
        for (h in listOfNotNull(here) + hosts.filter { it !== here && it.phase == Phase.Connected }) {
            SectionTitle(hosts.nameOf(h.host))
            Group {
                Item("New shell", icon = R.drawable.ic_plus, onClick = {
                    close()
                    onNew(h.host.id, null)
                })
                if (h === here) pane?.cwd?.let { cwd ->
                    Item("New shell here", shortPath(cwd), R.drawable.ic_folder_open, detailLines = 1, onClick = {
                        close()
                        onNew(h.host.id, cwd)
                    })
                }
                for (s in h.sessions.sortedByDescending { it.id }) {
                    val open = panes.find { it.hostId == h.host.id && it.session == s.id }
                    val shown = open != null && open.id == pane?.id
                    Item(
                        s.name(), s.cwd?.let(::shortPath), if (open != null) R.drawable.ic_square_terminal else R.drawable.ic_terminal, detailLines = 1,
                        iconTint = if (open != null) goatty.accentText.c else goatty.muted.c,
                        onClick = {
                            close()
                            if (open != null) onPane(open.id) else onOpen(h.host.id, s.id)
                        },
                        trailing = {
                            if (shown) Pill("Shown", goatty.accentTone) else if (open != null) Pill("Open", goatty.accentTone) else if (s.attached > 0u) Pill("In use")
                        },
                    )
                }
            }
        }
        Group {
            Item("All hosts", icon = R.drawable.ic_server, onClick = {
                close()
                onHosts()
            }, trailing = { Leads() })
        }
    }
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
                Body(target.path, goatty.muted.c)
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Pill(if (target.isDir) "Folder" else size(target.size), icon = if (target.isDir) R.drawable.ic_folder_open else R.drawable.ic_file_text)
                    target.line?.let { Pill("Line $it") }
                }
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
            Body("Getting the file")
        }
        return
    }
    Group(Modifier.padding(start = 12.dp, end = 12.dp, top = 14.dp)) {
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
            if (text == sheet.text) QuietButton("Join the lines", R.drawable.ic_wrap_text) { text = joined } else QuietButton("Separate lines again", R.drawable.ic_list) { text = sheet.text }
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
