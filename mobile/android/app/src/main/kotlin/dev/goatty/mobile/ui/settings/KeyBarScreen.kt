package dev.goatty.mobile.ui.settings

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.zIndex
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.AppDescription
import dev.goatty.mobile.core.BarKey
import dev.goatty.mobile.core.KeyAction
import dev.goatty.mobile.core.KeyLayout
import dev.goatty.mobile.core.KeyRow
import dev.goatty.mobile.core.KeyVariant
import dev.goatty.mobile.core.Modifier as ModifierKey
import dev.goatty.mobile.core.ModifierState
import dev.goatty.mobile.core.ModifierStates
import dev.goatty.mobile.core.ProgramRow
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.Field
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Leads
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.Choose
import dev.goatty.mobile.ui.hosts.PlainText
import dev.goatty.mobile.ui.terminal.KeyBar
import dev.goatty.mobile.ui.terminal.icon
import dev.goatty.mobile.ui.terminal.share
import dev.goatty.mobile.ui.tile
import dev.goatty.mobile.ui.words
import kotlin.math.roundToInt

/** A row of the bar, wherever it is. */
data class RowAt(val part: Part, val index: Int)

enum class Part { ALWAYS, MORE, PROGRAM }

fun KeyLayout.keysAt(at: RowAt): List<BarKey> = when (at.part) {
    Part.ALWAYS -> rows[at.index].keys
    Part.MORE -> more[at.index].keys
    Part.PROGRAM -> programs[at.index].keys
}

fun KeyLayout.with(at: RowAt, keys: List<BarKey>): KeyLayout = when (at.part) {
    Part.ALWAYS -> copy(rows = rows.replaced(at.index, KeyRow(keys)))
    Part.MORE -> copy(more = more.replaced(at.index, KeyRow(keys)))
    Part.PROGRAM -> copy(programs = programs.replaced(at.index, programs[at.index].copy(keys = keys)))
}

fun KeyLayout.without(at: RowAt): KeyLayout = when (at.part) {
    Part.ALWAYS -> copy(rows = rows.filterIndexed { i, _ -> i != at.index })
    Part.MORE -> copy(more = more.filterIndexed { i, _ -> i != at.index })
    Part.PROGRAM -> copy(programs = programs.filterIndexed { i, _ -> i != at.index })
}

fun KeyLayout.places(): List<Pair<RowAt, String>> =
    rows.indices.map { RowAt(Part.ALWAYS, it) to "Row ${it + 1}" } +
        more.indices.map { RowAt(Part.MORE, it) to "Under More, row ${it + 1}" } +
        programs.mapIndexed { i, p -> RowAt(Part.PROGRAM, i) to "In ${p.programs.joinToString()}" }

private fun <T> List<T>.replaced(at: Int, with: T) = mapIndexed { i, x -> if (i == at) with else x }

fun <T> List<T>.moved(from: Int, to: Int): List<T> = toMutableList().apply { add(to.coerceIn(0, size - 1), removeAt(from)) }

private data class Editing(val row: RowAt, val index: Int?, val key: BarKey)

@Composable
fun KeyBarScreen(state: AppState) {
    val layout by state.core.keyLayout.collectAsStateWithLifecycle()
    val settings by state.core.settings.collectAsStateWithLifecycle()
    val context = LocalContext.current
    val app = state.core.app
    val actions = remember { app.appActions() }
    var editing by remember { mutableStateOf<Editing?>(null) }
    var ask by remember { mutableStateOf<Any?>(null) }
    var menu by remember { mutableStateOf(false) }

    fun save(new: KeyLayout) = state.run({
        app.setKeyLayout(new)
        state.core.reread(Topic.SETTINGS)
    })

    val e = editing
    if (e != null) {
        BackHandler { editing = null }
        EditKey(
            e.key, e.index == null, e.row, layout.places(), actions, app::isChord,
            onBack = { editing = null },
            onDelete = {
                editing = null
                save(layout.with(e.row, layout.keysAt(e.row).filterIndexed { i, _ -> i != e.index }))
            },
            onSave = { key, to ->
                editing = null
                val here = layout.keysAt(e.row)
                save(
                    when {
                        e.index == null -> layout.with(to, layout.keysAt(to) + key)
                        to == e.row -> layout.with(e.row, here.mapIndexed { i, k -> if (i == e.index) key else k })
                        else -> layout.with(e.row, here.filterIndexed { i, _ -> i != e.index }).let { it.with(to, it.keysAt(to) + key) }
                    },
                )
            },
        )
        return
    }

    Page(
        "Keys and rows", { state.back() },
        actions = {
            Box {
                IconAction(R.drawable.ic_ellipsis, "More") { menu = true }
                DropdownMenu(menu, { menu = false }, containerColor = goatty.menu.c) {
                    for ((label, what, icon) in listOf(
                        Triple("Share layout", "share", R.drawable.ic_upload), Triple("Import layout", "import", R.drawable.ic_download), Triple("Reset layout", "reset", R.drawable.ic_rotate_ccw),
                    )) {
                        DropdownMenuItem({ Text(label) }, {
                            menu = false
                            if (what == "share") context.share(app.exportKeyLayout()) else ask = what
                        }, leadingIcon = { Glyph(icon, null, 18.dp) })
                    }
                }
            }
        },
        bottom = {
            Column(Modifier.background(goatty.sidebar.c, MaterialTheme.shapes.medium)) {
                KeyBar(layout, null, ModifierStates(ModifierState.OFF, ModifierState.OFF, ModifierState.OFF, ModifierState.OFF), settings, { _, _ -> }, { _, _, _ -> }, startOpen = false)
            }
        },
    ) {
        Body("Tap a key to change it. Drag its handle to move it.", goatty.muted.c)
        for ((at, title) in layout.places()) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                SectionTitle(title, Modifier.weight(1f))
                if (at.part == Part.PROGRAM) IconAction(R.drawable.ic_pencil, "Change the programs") { ask = at }
                if (!(at.part == Part.ALWAYS && layout.rows.size == 1)) IconAction(R.drawable.ic_trash, "Remove this row") { save(layout.without(at)) }
            }
            Group {
                Reorder(layout.keysAt(at), onMove = { from, to -> save(layout.with(at, layout.keysAt(at).moved(from, to))) }) { i, k -> editing = Editing(at, i, k) }
                Row(
                    Modifier.fillMaxWidth().tile().clickable { editing = Editing(at, null, BarKey("", KeyAction.Key(""), emptyList())) }.height(48.dp).padding(horizontal = 16.dp),
                    Arrangement.spacedBy(12.dp), Alignment.CenterVertically,
                ) {
                    Glyph(R.drawable.ic_plus, null, 18.dp, goatty.accentText.c)
                    Text("Add a key", color = goatty.accentText.c)
                }
            }
        }
        SectionTitle("Add a row")
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            QuietButton("Always shown", R.drawable.ic_plus, Modifier.fillMaxWidth()) { save(layout.copy(rows = layout.rows + KeyRow(emptyList()))) }
            QuietButton("Under More", R.drawable.ic_ellipsis, Modifier.fillMaxWidth()) { save(layout.copy(more = layout.more + KeyRow(emptyList()))) }
            QuietButton("For one program", R.drawable.ic_square_terminal, Modifier.fillMaxWidth()) { ask = "program" }
        }
    }

    when (val a = ask) {
        "reset" -> Ask("Reset the layout?", "Reset", {
            ask = null
            save(app.defaultKeyLayout())
        }, { ask = null }, danger = true) { Body("Your changes to the key bar are lost.") }
        "import" -> {
            var text by remember { mutableStateOf("") }
            var error by remember { mutableStateOf<String?>(null) }
            Ask("Import a layout", "Import", {
                state.run({
                    app.setKeyLayout(app.parseKeyLayout(text))
                    state.core.reread(Topic.SETTINGS)
                }, { ask = null }, { error = it.words() })
            }, { ask = null }, enabled = text.isNotBlank()) {
                Field(text, { text = it; error = null }, "Layout", hint = "Paste a shared layout here.", error = error, lines = 5, mono = true, keyboard = PlainText)
            }
        }
        "program", is RowAt -> {
            val at = a as? RowAt
            var text by remember { mutableStateOf(at?.let { layout.programs[it.index].programs.joinToString(", ") }.orEmpty()) }
            Ask(if (at == null) "Keys for a program" else "Programs", "Save", {
                ask = null
                val names = text.split(',', ' ').map { it.trim() }.filter { it.isNotEmpty() }
                save(
                    layout.copy(
                        programs = if (at == null) layout.programs + ProgramRow(names, emptyList())
                        else layout.programs.mapIndexed { i, p -> if (i == at.index) p.copy(programs = names) else p },
                    ),
                )
            }, { ask = null }, enabled = text.isNotBlank()) {
                Field(text, { text = it }, "Programs", placeholder = "htop, lazygit", hint = "The row shows up while one of them is in front.", keyboard = PlainText)
            }
        }
    }
}

/** Keys below each other, to be pulled into another order. */
@Composable
private fun Reorder(keys: List<BarKey>, onMove: (Int, Int) -> Unit, onEdit: (Int, BarKey) -> Unit) {
    var held by remember(keys) { mutableIntStateOf(-1) }
    var pulled by remember(keys) { mutableFloatStateOf(0f) }
    var height by remember { mutableIntStateOf(1) }
    val move by rememberUpdatedState(onMove)
    val target = if (held < 0) -1 else (held + (pulled / height).roundToInt()).coerceIn(0, keys.lastIndex)
    keys.forEachIndexed { i, k ->
        key(i) {
            // The others make room.
            val shift = when {
                held < 0 -> 0f
                i == held -> pulled
                i in (held + 1)..target -> -height.toFloat()
                i in target until held -> height.toFloat()
                else -> 0f
            }
            Box(Modifier.zIndex(if (i == held) 1f else 0f).offset { IntOffset(0, shift.roundToInt()) }.tile().background(if (i == held) goatty.surfaceHover.c else goatty.card.c)) {
                Row(
                    Modifier.fillMaxWidth().clickable { onEdit(i, k) }.height(48.dp).padding(start = 16.dp)
                        .semantics {
                            customActions = listOfNotNull(
                                if (i > 0) CustomAccessibilityAction("Move up") { move(i, i - 1); true } else null,
                                if (i < keys.lastIndex) CustomAccessibilityAction("Move down") { move(i, i + 1); true } else null,
                            )
                        },
                    Arrangement.spacedBy(12.dp), Alignment.CenterVertically,
                ) {
                    val icon = k.icon()
                    if (icon != null) Glyph(icon, null, 18.dp, goatty.text.c)
                    Text(k.label.ifBlank { k.action.words() }, maxLines = 1)
                    Text(
                        (listOf(k.action.words()) + k.variants.map { it.label }).joinToString("  "), Modifier.weight(1f), goatty.muted.c,
                        maxLines = 1, style = MaterialTheme.typography.bodySmall,
                    )
                    Box(
                        Modifier.size(48.dp).semantics { contentDescription = "Move ${k.label}" }.pointerInput(keys, i) {
                            detectVerticalDragGestures(
                                onDragStart = {
                                    height = size.height
                                    held = i
                                    pulled = 0f
                                },
                                onDragEnd = {
                                    val to = (i + (pulled / height).roundToInt()).coerceIn(0, keys.lastIndex)
                                    if (to != i) move(i, to) else held = -1
                                },
                                onDragCancel = { held = -1 },
                            ) { change, by ->
                                change.consume()
                                pulled += by
                            }
                        },
                        Alignment.Center,
                    ) { Glyph(R.drawable.ic_menu, null, 18.dp, goatty.faint.c) }
                }
            }
        }
    }
}

private fun KeyAction.words(): String = when (this) {
    is KeyAction.Key -> key
    is KeyAction.Text -> text.replace("\u001b", "Esc ").replace("\n", " Enter")
    is KeyAction.Modifier -> "holds ${modifier.name.lowercase()}"
    KeyAction.Arrows -> "arrow stick"
    is KeyAction.App -> action.replace('_', ' ')
}

private enum class Kind(val label: String) { KEY("A key"), TEXT("Text"), MODIFIER("A modifier for the next key"), ARROWS("The arrow stick"), APP("An action in goatty") }

private fun KeyAction.kind() = when (this) {
    is KeyAction.Key -> Kind.KEY
    is KeyAction.Text -> Kind.TEXT
    is KeyAction.Modifier -> Kind.MODIFIER
    KeyAction.Arrows -> Kind.ARROWS
    is KeyAction.App -> Kind.APP
}

/** Texts are edited with `\e` for Escape and line breaks as Enter. */
private fun KeyAction.value() = when (this) {
    is KeyAction.Key -> key
    is KeyAction.Text -> text.replace("\u001b", "\\e")
    else -> ""
}

@Composable
private fun EditKey(
    old: BarKey,
    new: Boolean,
    row: RowAt,
    places: List<Pair<RowAt, String>>,
    actions: List<AppDescription>,
    isChord: (String) -> Boolean,
    onBack: () -> Unit,
    onDelete: () -> Unit,
    onSave: (BarKey, RowAt) -> Unit,
) {
    var label by remember { mutableStateOf(old.label) }
    var kind by remember { mutableStateOf(old.action.kind()) }
    var value by remember { mutableStateOf(old.action.value()) }
    var modifier by remember { mutableStateOf((old.action as? KeyAction.Modifier)?.modifier ?: ModifierKey.CTRL) }
    var action by remember { mutableStateOf((old.action as? KeyAction.App)?.action ?: actions.first().action) }
    var variants by remember { mutableStateOf(old.variants.map { it.label to it.action }) }
    var to by remember { mutableStateOf(row) }
    var pick by remember { mutableStateOf<String?>(null) }

    val chordOk = kind != Kind.KEY || isChord(value)
    val made = when (kind) {
        Kind.KEY -> KeyAction.Key(value.trim())
        Kind.TEXT -> KeyAction.Text(value.replace("\\e", "\u001b"))
        Kind.MODIFIER -> KeyAction.Modifier(modifier)
        Kind.ARROWS -> KeyAction.Arrows
        Kind.APP -> KeyAction.App(action)
    }
    val fallback = when (kind) {
        Kind.KEY -> value
        Kind.TEXT -> value.take(8)
        Kind.MODIFIER -> modifier.name.lowercase().replaceFirstChar(Char::uppercase)
        Kind.ARROWS -> "Arrows"
        Kind.APP -> actions.find { it.action == action }?.label.orEmpty()
    }
    val fine = chordOk && (kind != Kind.TEXT || value.isNotEmpty()) && variants.all { (_, a) -> a !is KeyAction.Key || isChord(a.key) }

    Page(
        if (new) "New key" else "Change a key", onBack,
        actions = { if (!new) IconAction(R.drawable.ic_trash, "Delete", onClick = onDelete) },
        bottom = {
            PrimaryButton("Save", R.drawable.ic_save, Modifier.fillMaxWidth(), fine) {
                onSave(BarKey(label.ifBlank { fallback }, made, variants.map { (l, a) -> KeyVariant(l.ifBlank { a.value() }, a) }), to)
            }
        },
    ) {
        Group { Item("It sends", kind.label, onClick = { pick = "kind" }, trailing = { Leads() }) }
        when (kind) {
            Kind.KEY -> Field(
                value, { value = it }, "Key", placeholder = "ctrl-c", mono = true, keyboard = PlainText,
                hint = "For example escape, ctrl-c, alt-left, pageup or f5.",
                error = if (value.isNotEmpty() && !chordOk) "Unknown key" else null,
            )
            Kind.TEXT -> Field(value, { value = it }, "Text", mono = true, lines = 2, hint = "A new line presses Enter, \\e is Escape.", keyboard = PlainText.copy(imeAction = androidx.compose.ui.text.input.ImeAction.Default))
            Kind.MODIFIER -> Group { Item("Modifier", modifier.name.lowercase().replaceFirstChar(Char::uppercase), onClick = { pick = "modifier" }, trailing = { Leads() }) }
            Kind.ARROWS -> Body("Tap a side for one step, pull to repeat.", goatty.muted.c)
            Kind.APP -> Group { Item("Action", actions.find { it.action == action }?.label, onClick = { pick = "action" }, trailing = { Leads() }) }
        }
        Field(label, { label = it }, "Label", placeholder = fallback.ifBlank { null })
        Group { Item("Where", places.find { it.first == to }?.second, onClick = { pick = "row" }, trailing = { Leads() }) }
        if (kind != Kind.MODIFIER && kind != Kind.ARROWS) {
            SectionTitle("When held")
            variants.forEachIndexed { i, (l, a) ->
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Field(l, { t -> variants = variants.mapIndexed { j, v -> if (j == i) t to v.second else v } }, "Label", Modifier.weight(1f), keyboard = PlainText)
                    if (a is KeyAction.Key) {
                        Field(
                            a.key, { t -> variants = variants.mapIndexed { j, v -> if (j == i) v.first to KeyAction.Key(t) else v } }, "Key", Modifier.weight(1.4f),
                            mono = true, keyboard = PlainText, error = if (a.key.isNotEmpty() && !isChord(a.key)) "Unknown" else null,
                        )
                    } else {
                        Text(a.words(), Modifier.weight(1.4f), goatty.muted.c, maxLines = 1)
                    }
                    IconAction(R.drawable.ic_x, "Remove") { variants = variants.filterIndexed { j, _ -> j != i } }
                }
            }
            QuietButton("Add", R.drawable.ic_plus) { variants = variants + ("" to KeyAction.Key("")) }
        }
    }
    when (pick) {
        "kind" -> Choose("It sends", Kind.entries.map { it to it.label }, kind, { pick = null }) {
            if (it != kind) value = ""
            kind = it
        }
        "modifier" -> Choose("Modifier", ModifierKey.entries.map { it to it.name.lowercase().replaceFirstChar(Char::uppercase) }, modifier, { pick = null }) { modifier = it }
        "action" -> Choose("Action", actions.map { it.action to it.label }, action, { pick = null }) { action = it }
        "row" -> Choose("Where", places, to, { pick = null }) { to = it }
    }
}
