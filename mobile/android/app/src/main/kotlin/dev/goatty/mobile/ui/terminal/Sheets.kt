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
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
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
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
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
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.core.content.FileProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.CloseBusy
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.LinkTarget
import dev.goatty.mobile.core.PaneSpot
import dev.goatty.mobile.core.PaneView
import dev.goatty.mobile.core.PasteWarning
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.core.TabView
import dev.goatty.mobile.core.Target
import dev.goatty.mobile.core.WorkspaceAction
import dev.goatty.mobile.core.WorkspaceView
import dev.goatty.mobile.core.joinLines
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Asking
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.Code
import dev.goatty.mobile.ui.Empty
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Leads
import dev.goatty.mobile.ui.LocalWindow
import dev.goatty.mobile.ui.NameDialog
import dev.goatty.mobile.ui.NoGroup
import dev.goatty.mobile.ui.Pill
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.Stepper
import dev.goatty.mobile.ui.SwitchItem
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.copy
import dev.goatty.mobile.ui.front
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.Place
import dev.goatty.mobile.ui.hosts.size
import dev.goatty.mobile.ui.label
import dev.goatty.mobile.ui.waits
import dev.goatty.mobile.ui.words
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@Composable
fun Sheets(term: TerminalState, ws: WorkspaceView, tab: TabView, pane: PaneView?, hosts: List<HostView>, panes: List<PaneView>) {
    val app = term.app
    val close = { term.closeSheet() }

    /** Close the sheet, then do it. */
    fun act(action: WorkspaceAction) {
        term.closeSheet()
        app.act(action)
    }

    fun does(name: String) {
        // Text sizes are tried out with the menu open.
        if (name !in STAYS) term.closeSheet()
        if (!term.onAction(name)) app.say("Nothing to do here.")
    }
    when (val sheet = term.sheet) {
        null -> {}
        Sheet.Menu -> Bottom(close) {
            val settings by app.core.settings.collectAsStateWithLifecycle()
            TerminalMenu(
                pane, hosts.find { it.host.id == tab.hostId }, hosts, term.status?.selection == true, settings.fontSize, term.touchProgram,
                several = tab.panes.size > 1, waiting = waits(app), onAction = ::does, onTouch = { term.touchProgram = it },
            )
        }
        is Sheet.Tab, is Sheet.Rename, is Sheet.Close -> TabSheets(app, sheet, ws, hosts, tab) { if (it == null) term.closeSheet() else term.sheet = it }
        Sheet.Panes -> Bottom(close) {
            PanesSheet(tab, term.split || (LocalWindow.current.wide && tab.zoomed), onPane = { act(WorkspaceAction.FocusPane(tab.id, it.session)) }, onAction = ::does)
        }
        is Sheet.PickTab -> Bottom(close) {
            // Panes stay on their host.
            val others = ws.tabs.filter { it.id != tab.id && it.hostId == tab.hostId }
            PickTab(sheet.merge, others, tabNames(ws.tabs).filterIndexed { i, _ -> ws.tabs[i] in others }) { picked ->
                act(
                    when {
                        sheet.merge -> WorkspaceAction.MergeTab(picked!!.id, tab.id)
                        else -> WorkspaceAction.MovePane(picked?.id)
                    },
                )
            }
        }
        is Sheet.Busy -> {
            val context = LocalContext.current
            Ask("${sheet.program} is running", "Copy it", {
                context.copy(sheet.line)
                term.closeSheet()
                term.pick(null)
            }, close) {
                Body("It would get what you insert. Copy the command, or try again at the prompt.")
                Code(sheet.line)
            }
        }
        is Sheet.Link -> Bottom(close) { LinkSheet(term, sheet) }
        is Sheet.Paste -> PasteDialog(sheet, check = { term.pane?.pasteWarnings(it).orEmpty() }, onPaste = {
            term.closeSheet()
            term.paste(it, true)
        }, onDismiss = close)
    }
}

/** What's done with a single tab, over the terminal and over all of them. [front]: the one others can be brought into. */
@Composable
fun TabSheets(app: AppState, sheet: Sheet?, ws: WorkspaceView, hosts: List<HostView>, front: TabView?, show: (Sheet?) -> Unit) {
    val close = { show(null) }
    fun act(action: WorkspaceAction) {
        close()
        app.act(action)
    }
    when (sheet) {
        is Sheet.Tab -> {
            val t = ws.tabs.find { it.id == sheet.id }
            if (t == null) LaunchedEffect(sheet) { close() } else Bottom(close) {
                val look by produceState("", t.front?.pane) {
                    value = withContext(Dispatchers.IO) { t.front?.pane?.let(app.core.app::pane)?.let { lastLines(it.screenText(), LOOK) }.orEmpty() }
                }
                val at = ws.tabs.indexOf(t)
                TabMenu(t, tabNames(ws.tabs)[at], hosts.find { it.host.id == t.hostId }, hosts, at, ws.tabs.size, ws.hosts.size > 1, TabActions(
                    rename = { show(Sheet.Rename(t.id)) },
                    duplicate = { act(WorkspaceAction.DuplicateTab(t.id)) },
                    move = { app.act(WorkspaceAction.MoveTab(t.id, it)) },
                    merge = front?.takeIf { t.id != it.id && t.hostId == it.hostId }?.let { { act(WorkspaceAction.MergeTab(t.id, it.id)) } },
                    detach = { act(WorkspaceAction.DetachTab(t.id)) },
                    detachOthers = { act(WorkspaceAction.DetachOthers(t.id)) },
                    detachHost = {
                        close()
                        app.asking = Asking.DetachHost(t.hostId)
                    },
                    close = {
                        close()
                        closing(app, t, show)
                    },
                    closeOthers = {
                        close()
                        closingOthers(app, t, ws, show)
                    },
                ), look)
            }
        }
        is Sheet.Rename -> {
            val t = ws.tabs.find { it.id == sheet.id }
            NameDialog("Rename the tab", t?.name.orEmpty(), t?.front?.label().orEmpty(), "Empty: named after what runs in it", onDismiss = close) { act(WorkspaceAction.RenameTab(sheet.id, it.ifBlank { null })) }
        }
        is Sheet.Close -> Ask(
            "Close ${sheet.name}?", "Close", danger = true, dismiss = "Keep it running",
            onConfirm = {
                close()
                app.actAll(sheet.close)
            },
            onDismiss = close,
            onOther = {
                close()
                app.actAll(sheet.detach)
            },
        ) { Body("Something still runs in it and would stop. If you keep it running, you find it under All tabs and on the start screen.") }
        else -> {}
    }
}

/** Ends what runs in it, after asking if something does. */
fun closing(app: AppState, tab: TabView, show: (Sheet?) -> Unit) =
    closing(app, tab.panes, tab.label, listOf(WorkspaceAction.CloseTab(tab.id)), listOf(WorkspaceAction.DetachTab(tab.id)), show)

fun closingOthers(app: AppState, tab: TabView, ws: WorkspaceView?, show: (Sheet?) -> Unit) = closing(
    app, ws?.tabs.orEmpty().filter { it.id != tab.id }.flatMap { it.panes }, "the other tabs",
    listOf(WorkspaceAction.CloseOthers(tab.id)), listOf(WorkspaceAction.DetachOthers(tab.id)), show,
)

internal fun closing(app: AppState, panes: List<PaneSpot>, name: String, close: List<WorkspaceAction>, detach: List<WorkspaceAction>, show: (Sheet?) -> Unit) {
    val runs = panes.any { it.busy && !it.ended }
    val setting = app.core.settings.value.closeBusy
    when {
        !runs || setting == CloseBusy.CLOSE -> app.actAll(close)
        setting == CloseBusy.DETACH -> app.actAll(detach)
        else -> show(Sheet.Close(name, close, detach))
    }
}

/** The last thing a terminal says, for a preview. An editor's empty lines say nothing. */
internal fun lastLines(rows: List<String>, count: Int): String = rows.map { it.trimEnd() }.dropLastWhile { l -> l.none(Char::isLetterOrDigit) }.takeLast(count).joinToString("\n")

private val STAYS = setOf("increase_font_size", "decrease_font_size", "reset_font_size")

/**
 * A sheet over what's there. Its content can `leave`: the sheet goes down, and
 * then something happens. It's only as high as it needs to be. If it still
 * has to scroll, a finger on its rows only scrolls, and the sheet itself moves
 * by its handle: both at once fight over every pixel, which flickers.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun Bottom(onClose: () -> Unit, content: @Composable ColumnScope.(leave: (then: () -> Unit) -> Unit) -> Unit) {
    val scroll = rememberScrollState()
    val keep = remember(scroll) { KeepScrolling { scroll.maxValue > 0 } }
    val room = LocalWindowInfo.current.containerSize.height
    val window = LocalWindow.current
    // A sheet as wide as a tablet would be mostly empty.
    if (window.wide) {
        Dialog(onClose, DialogProperties(usePlatformDefaultWidth = false)) {
            Surface(Modifier.widthIn(max = 460.dp).padding(16.dp), MaterialTheme.shapes.extraLarge, goatty.dialog.c, goatty.text.c) {
                Column(Modifier.heightIn(max = with(LocalDensity.current) { (room * 0.8f).toDp() }).verticalScroll(scroll).padding(top = 20.dp, bottom = 14.dp)) { NoGroup { content { it() } } }
            }
        }
        return
    }
    val sheet = rememberBottomSheetState(SheetValue.Hidden, setOf(SheetValue.Hidden, SheetValue.Expanded))
    val scope = rememberCoroutineScope()
    ModalBottomSheet(
        onClose, sheetState = sheet,
        sheetMaxWidth = 560.dp, containerColor = goatty.dialog.c, contentColor = goatty.text.c, scrimColor = goatty.scrim.c,
    ) {
        Column(
            Modifier.heightIn(max = with(LocalDensity.current) { (room * 0.72f).toDp() }).nestedScroll(keep).verticalScroll(scroll)
                .navigationBarsPadding().padding(bottom = 12.dp),
        ) { NoGroup { content { then -> scope.launch { sheet.hide() }.invokeOnCompletion { then() } } } }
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
    host: HostView?,
    hosts: List<HostView>,
    selection: Boolean,
    textSize: Float,
    touchProgram: Boolean,
    /** The tab has more than one pane. */
    several: Boolean = false,
    /** Something in the settings needs the user. */
    waiting: Boolean = false,
    onAction: (String) -> Unit = {},
    onTouch: (Boolean) -> Unit = {},
) {
    Row(Modifier.fillMaxWidth().padding(start = 20.dp, end = 8.dp, bottom = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f), Arrangement.spacedBy(3.dp)) {
            Text(pane?.label() ?: "Shell", style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Place(host, hosts, pane?.cwd)
        }
        IconAction(R.drawable.ic_search, "Search everything") { onAction("command_palette") }
        BadgedBox({ if (waiting) Badge(Modifier.offset((-12).dp, 10.dp), containerColor = goatty.warning.c) }) { IconAction(R.drawable.ic_sliders, if (waiting) "Settings, something waits for you" else "Settings") { onAction("open_settings") } }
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
            Group { Item(if (LocalWindow.current.wide) "Fit to screen" else "Fit to phone", "Another device sets the size now", R.drawable.ic_maximize_2, onClick = { onAction("take_session_size") }) }
        }
        Group {
            Item("Text size", icon = R.drawable.ic_case_sensitive, trailing = {
                Stepper("${(textSize * 10).toInt() / 10f}".removeSuffix(".0"), "Smaller text", "Bigger text", { onAction("decrease_font_size") }, { onAction("increase_font_size") })
            })
            if (pane?.usesMouse == true) SwitchItem("Touch controls the program", "Off: touch scrolls and selects", touchProgram, R.drawable.ic_hand, onChange = onTouch)
            Item("Read last output", "Full screen, with search", R.drawable.ic_file_text, onClick = { onAction("view_last_output") })
        }
        Group { Item("Snippets", "Commands with blanks to fill in", R.drawable.ic_braces, onClick = { onAction("snippets") }, trailing = { Leads() }) }
        if (pane?.lineEditing == true) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                QuietButton("Add sudo", R.drawable.ic_shield, Modifier.weight(1f)) { onAction("toggle_sudo") }
                QuietButton("Clear screen", R.drawable.ic_eraser, Modifier.weight(1f)) { onAction("clear_screen") }
            }
        }
        Group {
            Item("All tabs", icon = R.drawable.ic_list, onClick = { onAction("list_sessions") }, trailing = { Leads() })
            Item("Panes", if (several) null else "Split this tab", R.drawable.ic_columns_2, onClick = { onAction("panes") }, trailing = { Leads() })
        }
        Group {
            Item(if (several) "Detach the pane" else "Detach the tab", "Keeps running on the host", R.drawable.ic_archive, onClick = { onAction("detach_pane") })
            Item(if (several) "Close the pane" else "Close the tab", icon = R.drawable.ic_x, iconTint = goatty.dangerTone.text.c, titleColor = goatty.dangerTone.text.c, onClick = { onAction("close_pane") })
        }
    }
}

@Composable
internal fun Big(icon: Int, label: String, modifier: Modifier, onClick: () -> Unit) {
    Surface(onClick, modifier, shape = MaterialTheme.shapes.medium, color = goatty.control.c) {
        Column(Modifier.padding(4.dp, 14.dp), Arrangement.spacedBy(8.dp), Alignment.CenterHorizontally) {
            Glyph(icon, null, 21.dp, goatty.text.c)
            Text(label, color = goatty.text.c, maxLines = 1, textAlign = TextAlign.Center, style = MaterialTheme.typography.labelMedium)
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
            app.core.panes.value.find { it.id == term.id }?.let { app.open(Target.Shell(it.hostId, dir)) }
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
