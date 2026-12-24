package dev.goatty.mobile.ui.setup

import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.BarKey
import dev.goatty.mobile.core.CommandDraft
import dev.goatty.mobile.core.CommandRow
import dev.goatty.mobile.core.KeyAction
import dev.goatty.mobile.core.KeyRow
import dev.goatty.mobile.core.OpensIn
import dev.goatty.mobile.core.ShortcutCheck
import dev.goatty.mobile.core.ShortcutGroup
import dev.goatty.mobile.core.ShortcutRow
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.core.sendsKey
import dev.goatty.mobile.terminal.HardwareKeys
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.Choice
import dev.goatty.mobile.ui.ChoiceRow
import dev.goatty.mobile.ui.Empty
import dev.goatty.mobile.ui.Field
import dev.goatty.mobile.ui.FilterField
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Leads
import dev.goatty.mobile.ui.Menu
import dev.goatty.mobile.ui.MenuItem
import dev.goatty.mobile.ui.Mono
import dev.goatty.mobile.ui.Notice
import dev.goatty.mobile.ui.Option
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.Pill
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.Segments
import dev.goatty.mobile.ui.below
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.More
import dev.goatty.mobile.ui.hosts.PlainText
import dev.goatty.mobile.ui.settings.TextsRow
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** Something of the app's own settings that the core keeps. */
private fun AppState.keep(done: () -> Unit = {}, work: () -> Unit) = run({
    work()
    core.reread(Topic.SETTINGS)
}, { done() })

private val PLACES = listOf(
    Option(OpensIn.CURRENT, "In the terminal in front"), Option(OpensIn.TAB, "In a new tab"), Option(OpensIn.SPLIT_RIGHT, "Split to the right"), Option(OpensIn.SPLIT_DOWN, "Split downwards"),
    Option(OpensIn.SPLIT_LEFT, "Split to the left"), Option(OpensIn.SPLIT_UP, "Split upwards"), Option(OpensIn.FLOATING, "In a floating pane"),
)

/** Changes to the settings the core keeps make it look again. */
@Composable
private fun rememberCommands(state: AppState): List<CommandRow> {
    val (_, setup) = rememberSetup(state)
    val settings by state.core.settings.collectAsStateWithLifecycle()
    val layout by state.core.keyLayout.collectAsStateWithLifecycle()
    var round by remember { mutableStateOf(0) }
    LaunchedEffect(state.top) { round++ }
    val rows by produceState(emptyList<CommandRow>(), setup, settings, layout, round) { value = withContext(Dispatchers.Default) { state.core.app.commands(setup?.hostId, null) } }
    return rows
}

@Composable
fun CommandsScreen(state: AppState) {
    val all = rememberCommands(state)
    var round by remember { mutableStateOf(0) }
    Page("Custom commands", { state.back() }, actions = { IconAction(R.drawable.ic_plus, "New command", goatty.text.c) { state.go(Screen.EditCommand(null)) } }) {
        CommandsPage(all, CommandActions(
            edit = { state.go(Screen.EditCommand(it.action)) }, new = { state.go(Screen.EditCommand(null)) },
            pin = { c ->
                state.keep({ state.say("On the key bar, under More") }) {
                    val layout = state.core.app.keyLayout()
                    val key = BarKey(c.title.take(14).trim(), KeyAction.App(c.action), emptyList())
                    val more = layout.more.ifEmpty { listOf(KeyRow(emptyList())) }
                    if ((layout.rows + layout.more).none { r -> r.keys.any { it.action == key.action } }) state.core.app.setKeyLayout(layout.copy(more = listOf(KeyRow(more[0].keys + key)) + more.drop(1)))
                }
            },
            shortcut = { state.go(Screen.Shortcut(it.action)) },
            place = { c, to -> state.keep({ round++ }) { state.core.app.setCommandPlace(c.action, to) } },
        ))
    }
}

class CommandActions(
    val edit: (CommandRow) -> Unit = {}, val new: () -> Unit = {}, val pin: (CommandRow) -> Unit = {}, val shortcut: (CommandRow) -> Unit = {}, val place: (CommandRow, OpensIn) -> Unit = { _, _ -> },
)

@Composable
fun CommandsPage(all: List<CommandRow>, does: CommandActions = CommandActions()) {
    val (mine, theirs) = all.partition { it.source == null }
    if (mine.isEmpty()) {
        Empty(R.drawable.ic_play, "None of your own yet", "A program to start, or keys to send, from the search and the key bar.") { PrimaryButton("New command", R.drawable.ic_plus, onClick = does.new) }
    }
    for ((title, some) in listOf("Yours" to mine) + theirs.groupBy { it.source!! }.toList()) {
        if (some.isEmpty()) continue
        SectionTitle(title)
        Group { for (c in some) Command(c, does) }
    }
}

@Composable
private fun Command(c: CommandRow, does: CommandActions) {
    var menu by remember { mutableStateOf(false) }
    var placing by remember { mutableStateOf(false) }
    Item(c.title, onClick = { if (c.source == null) does.edit(c) else menu = true }, below = {
        Text(c.detail, color = goatty.muted.c, fontFamily = Mono, style = MaterialTheme.typography.bodyMedium, maxLines = 1)
        if (c.keys.isNotEmpty()) Keys(c.keys)
    }, trailing = {
        Box {
            IconAction(R.drawable.ic_ellipsis, "More for ${c.title}") { menu = true }
            Menu(menu, { menu = false }) {
                fun then(what: () -> Unit) = {
                    menu = false
                    what()
                }
                if (c.source == null) MenuItem("Change it", R.drawable.ic_pencil, onClick = then { does.edit(c) })
                MenuItem("Put on the key bar", R.drawable.ic_command, onClick = then { does.pin(c) })
                MenuItem("Shortcut", R.drawable.ic_keyboard, onClick = then { does.shortcut(c) })
                if (c.source != null) MenuItem("Where it opens", R.drawable.ic_columns_2, onClick = then { placing = true })
            }
        }
        if (placing) Choice("Where it opens", PLACES, c.opensIn, { placing = false }) { does.place(c, it) }
    })
}

@Composable
fun EditCommandScreen(state: AppState, action: String?) {
    val app = state.core.app
    val start = remember { action?.let { runCatching { app.commandDraft(it) }.getOrNull() } ?: CommandDraft("", "", "", OpensIn.CURRENT, emptyList(), emptyList(), emptyList()) }
    var draft by remember { mutableStateOf(start) }
    val problem = remember(draft) { app.commandProblem(draft) }
    EditCommandPage(draft, problem, draft != start, { state.back() }, { draft = it }, onDelete = action?.let { { state.keep({ state.back() }) { app.deleteCommand(it) } } }) {
        state.keep({ state.back() }) { app.saveCommand(draft) }
    }
}

@Composable
fun EditCommandPage(d: CommandDraft, problem: String?, changed: Boolean, onBack: () -> Unit = {}, onChange: (CommandDraft) -> Unit = {}, onDelete: (() -> Unit)? = null, onSave: () -> Unit = {}) {
    var keys by rememberSaveable { mutableStateOf(d.sends.isNotEmpty()) }
    val missing = when {
        d.title.isBlank() -> "Give it a title first"
        keys && d.sends.isEmpty() -> "Add a key first"
        !keys && d.run.isBlank() -> "Type a command first"
        else -> null
    }
    EditorPage(if (d.id.isEmpty()) "New command" else "Change command", changed, missing ?: problem, onBack, onSave, onDelete, d.title) {
        Segments(listOf(false to "Runs something", true to "Presses keys"), keys, icons = listOf(R.drawable.ic_play, R.drawable.ic_keyboard)) {
            keys = it
            onChange(if (it) d.copy(run = "") else d.copy(sends = emptyList()))
        }
        Field(d.title, { onChange(d.copy(title = it)) }, "Title", placeholder = if (keys) "Save and quit" else "Git overview")
        if (keys) {
            Group {
                TextsRow("Keys and texts", "One after the other. What isn't a key like escape or ctrl-c is typed.", "Add one", "escape", d.sends) { onChange(d.copy(sends = it)) }
                TextsRow("Only in these programs", "Empty: in all of them", "Add a program", "vim", d.programs) { onChange(d.copy(programs = it)) }
            }
            val (press, type) = d.sends.partition { sendsKey(it) }
            if (d.sends.isNotEmpty()) Body(listOfNotNull("Presses ${press.joinToString { spoken(it) }}".takeIf { press.isNotEmpty() }, "types ${type.joinToString(" ") { it.removePrefix("text:") }}".takeIf { type.isNotEmpty() }).joinToString(", ").replaceFirstChar(Char::uppercase), goatty.muted.c)
        } else {
            Field(d.run, { onChange(d.copy(run = it)) }, "Command", placeholder = "lazygit", mono = true, keyboard = PlainText)
            Group { ChoiceRow("Where it opens", PLACES, d.opensIn) { onChange(d.copy(opensIn = it)) } }
        }
        if (problem != null && missing == null) Notice(goatty.warningTone, problem, null, R.drawable.ic_triangle_alert)
        Group { TextsRow("Search words", "What else you may call it", "Add a word", "git", d.words) { onChange(d.copy(words = it)) } }
    }
}

// ---- shortcuts ----

/** The keys held, and the one pressed last. */
private fun parts(key: String): List<String> = if (key.endsWith("-")) key.dropLast(1).split('-').filter { it.isNotEmpty() } + "-" else key.split('-')

/** `ctrl-shift-t` as it's written on keys. */
fun spoken(key: String): String = parts(key).joinToString("+") { if (it.length == 1) it.uppercase() else it.replaceFirstChar(Char::uppercase) }

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Keys(keys: List<String>) = FlowRow(Modifier.padding(top = 3.dp), Arrangement.spacedBy(6.dp), Arrangement.spacedBy(4.dp)) { for (k in keys) Pill(spoken(k)) }

@Composable
private fun rememberShortcuts(state: AppState): Pair<List<ShortcutGroup>, () -> Unit> {
    val (_, setup) = rememberSetup(state)
    var round by remember { mutableStateOf(0) }
    LaunchedEffect(state.top) { round++ }
    val all by produceState(emptyList<ShortcutGroup>(), setup?.plugins, round) { value = withContext(Dispatchers.Default) { state.core.app.shortcuts(setup?.hostId) } }
    return all to { round++ }
}

@Composable
fun ShortcutsScreen(state: AppState) {
    val (all, again) = rememberShortcuts(state)
    var menu by remember { mutableStateOf(false) }
    var asking by remember { mutableStateOf(false) }
    Page("Shortcuts", { state.back() }, scroll = false, list = true, actions = {
        Box {
            IconAction(R.drawable.ic_ellipsis, "More", goatty.text.c) { menu = true }
            Menu(menu, { menu = false }) {
                MenuItem("Reset all shortcuts", R.drawable.ic_rotate_ccw, enabled = all.any { g -> g.rows.any { it.changed } }) {
                    menu = false
                    asking = true
                }
            }
        }
    }) { ShortcutsPage(all) { state.go(Screen.Shortcut(it.action)) } }
    if (asking) Ask("Reset all shortcuts?", "Reset", {
        asking = false
        state.keep(again) { state.core.app.resetShortcuts(null) }
    }, { asking = false }, danger = true) { Body("They become what goatty starts with.") }
}

@Composable
fun ColumnScope.ShortcutsPage(all: List<ShortcutGroup>, onOpen: (ShortcutRow) -> Unit = {}) {
    var query by rememberSaveable { mutableStateOf("") }
    FilterField(query, { query = it }, "Search shortcuts")
    val words = query.trim().lowercase().split(' ')
    val fits = { r: ShortcutRow -> words.all { w -> w in "${r.label} ${r.action} ${r.keys.joinToString(" ") { "$it ${spoken(it)}" }}".lowercase() } }
    LazyColumn(Modifier.weight(1f), contentPadding = below(24.dp)) {
        val shown = all.map { g -> ShortcutGroup(g.title, g.rows.filter(fits)) }.filter { it.rows.isNotEmpty() }
        if (shown.isEmpty() && all.isNotEmpty()) item { Empty(R.drawable.ic_search, "Nothing found") }
        for (g in shown) {
            item("title ${g.title}") { SectionTitle(g.title, Modifier.padding(bottom = 10.dp)) }
            group(g.rows, { it.action }) { r ->
                Item(r.label, onClick = { onOpen(r) }, below = { if (r.keys.isEmpty()) Text("None", color = goatty.faint.c, style = MaterialTheme.typography.bodyMedium) else Keys(r.keys) }, trailing = { Leads() })
            }
        }
    }
}

@Composable
fun ShortcutScreen(state: AppState, action: String) {
    val (all, again) = rememberShortcuts(state)
    val app = state.core.app
    val r = all.flatMap { it.rows }.find { it.action == action }
    var adding by remember { mutableStateOf(false) }
    Page(r?.label ?: "Shortcut", { state.back() }, actions = {
        if (r?.changed == true) IconAction(R.drawable.ic_rotate_ccw, "Reset", goatty.text.c) { state.keep(again) { app.resetShortcuts(action) } }
    }) {
        if (r == null) return@Page
        ShortcutPage(r, { app.checkShortcut(action, it).warning }, onRemove = { k -> state.keep(again) { app.setShortcut(action, k, false) } }) { adding = true }
    }
    if (adding) Recorder({ app.checkShortcut(action, it) }, app::isChord, { app.spellKey(it) }, { adding = false }) { key ->
        adding = false
        state.keep(again) { app.setShortcut(action, key, true) }
    }
}

@Composable
fun ShortcutPage(r: ShortcutRow, warning: (String) -> String? = { null }, onRemove: (String) -> Unit = {}, onAdd: () -> Unit = {}) {
    Group {
        for (k in r.keys) Item(spoken(k), remember(k) { warning(k) }, icon = R.drawable.ic_keyboard, trailing = { IconAction(R.drawable.ic_x, "Remove ${spoken(k)}") { onRemove(k) } })
        Item(if (r.keys.isEmpty()) "Add a shortcut" else "Add another", icon = R.drawable.ic_plus, onClick = onAdd)
    }
    Body("For a keyboard connected to this phone.", goatty.muted.c)
}

/** Press it on a real keyboard, or put it together by touch. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun Recorder(check: (String) -> ShortcutCheck, isChord: (String) -> Boolean, spell: (dev.goatty.mobile.core.KeyInput) -> String?, onDismiss: () -> Unit, start: String = "", onKey: (String) -> Unit) {
    var key by remember { mutableStateOf<String?>(null) }
    Ask("New shortcut", "Use it", { key?.let(onKey) }, onDismiss, enabled = key != null) { RecorderParts(check, isChord, spell, start) { key = it } }
}

/** [onKey] gets nothing while what's there can't be used. */
@Composable
fun RecorderParts(check: (String) -> ShortcutCheck, isChord: (String) -> Boolean, spell: (dev.goatty.mobile.core.KeyInput) -> String?, start: String = "", onKey: (String?) -> Unit) {
    var held by remember { mutableStateOf(if (start.isEmpty()) setOf("ctrl") else parts(start).dropLast(1).toSet()) }
    var last by remember { mutableStateOf(if (start.isEmpty()) "" else parts(start).last()) }
    val key = (listOf("ctrl", "alt", "shift").filter { it in held } + last.trim().lowercase()).joinToString("-")
    val known = last.isNotBlank() && isChord(key)
    val c = remember(key, known) { if (known) check(key) else null }
    val map = remember { HardwareKeys() }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    val usable = known && c?.problem == null
    LaunchedEffect(key, usable) { onKey(key.takeIf { usable }) }
    Column(
        Modifier.fillMaxWidth().onPreviewKeyEvent {
            // Letters typed on the phone's keyboard come as text, not as keys.
            val e = it.nativeKeyEvent
            if (e.device?.isVirtual != false || HardwareKeys.isModifier(e.keyCode) || e.keyCode == android.view.KeyEvent.KEYCODE_BACK) return@onPreviewKeyEvent false
            if (it.type == KeyEventType.KeyDown) map.map(e)?.let(spell)?.let { spelled ->
                held = parts(spelled).dropLast(1).toSet()
                last = parts(spelled).last()
            }
            true
        }.focusRequester(focus).focusable(),
        Arrangement.spacedBy(12.dp),
    ) {
        Body("Press it on your keyboard, or put it together here.", goatty.muted.c)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            for (m in listOf("ctrl", "alt", "shift")) FilterChip(m in held, { held = if (m in held) held - m else held + m }, { Text(m.replaceFirstChar(Char::uppercase)) })
        }
        // Above the field, or the keyboard would cover it.
        c?.problem?.let { Notice(goatty.warningTone, it, null, R.drawable.ic_triangle_alert) }
        if (c?.problem == null) {
            c?.takenBy?.let { Notice(goatty.warningTone, "Taken from: $it", null, R.drawable.ic_info) }
            c?.warning?.let { Notice(goatty.warningTone, it, null, R.drawable.ic_info) }
        }
        Field(last, { last = it }, "Key", placeholder = "t", hint = "A letter, or a name like f5, left or enter.", error = if (last.isNotBlank() && !known) "Unknown key" else null, keyboard = PlainText)
    }
}
