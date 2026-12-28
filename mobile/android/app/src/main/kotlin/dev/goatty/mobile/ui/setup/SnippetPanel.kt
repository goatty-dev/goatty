package dev.goatty.mobile.ui.setup

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Checkbox
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.goatty.mobile.R
import dev.goatty.mobile.core.BlankKind
import dev.goatty.mobile.core.FillField
import dev.goatty.mobile.core.FillingInterface
import dev.goatty.mobile.core.HostSetup
import dev.goatty.mobile.core.SetupState
import dev.goatty.mobile.core.SnippetRow
import dev.goatty.mobile.core.Suggested
import dev.goatty.mobile.core.Suggestion
import dev.goatty.mobile.ui.ChoiceItem
import dev.goatty.mobile.ui.Empty
import dev.goatty.mobile.ui.FilterField
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Menu
import dev.goatty.mobile.ui.MenuItem
import dev.goatty.mobile.ui.Mono
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.More
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

/*
 * Snippets over the terminal. They take the place of the key bar, right above
 * the keyboard if that's open, so the command and the prompt it goes to are
 * both to see.
 */

/** The frame of what lies in the key bar's place. */
@Composable
private fun Panel(modifier: Modifier, content: @Composable ColumnScope.() -> Unit) {
    val shape = RoundedCornerShape(topStart = 18.dp, topEnd = 18.dp)
    Column(modifier.fillMaxWidth().clip(shape).background(goatty.dialog.c).border(1.dp, goatty.border.c, shape).padding(top = 8.dp), content = content)
}

class SnippetActions(
    val pick: (SnippetRow) -> Unit = {},
    val copy: (SnippetRow) -> Unit = {},
    val edit: (SnippetRow) -> Unit = {},
    val pin: (SnippetRow) -> Unit = {},
    val new: () -> Unit = {},
    val saveTyped: (() -> Unit)? = null,
    val close: () -> Unit = {},
)

/** All of them, those used last first. [typing]: somebody is at the keyboard and goes on typing. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun SnippetPicker(setup: HostSetup?, height: Dp, typing: Boolean, does: SnippetActions, start: String = "") {
    var query by remember { mutableStateOf(start) }
    var topic by remember { mutableStateOf<String?>(null) }
    var chosen by remember { mutableIntStateOf(0) }
    val all = remember(setup?.snippets) { setup?.snippets.orEmpty().filter { it.enabled } }
    val shown = remember(all, query, topic) { matching(all, query, topic) }
    val focus = remember { FocusRequester() }
    val list = rememberLazyListState()
    val keyboard = LocalSoftwareKeyboardController.current
    BackHandler(onBack = does.close)
    LaunchedEffect(Unit) { if (typing) focus.requestFocus() }
    LaunchedEffect(query, topic) {
        chosen = 0
        list.scrollToItem(0)
    }
    // Whoever looks through the list needs the room more than the keys.
    val dragged = list.interactionSource
    LaunchedEffect(list) { dragged.interactions.collect { if (it is androidx.compose.foundation.interaction.DragInteraction.Start) keyboard?.hide() } }
    Panel(
        Modifier.height(height).onPreviewKeyEvent {
            if (it.type != KeyEventType.KeyDown) return@onPreviewKeyEvent false
            when (it.key) {
                Key.DirectionDown -> chosen = (chosen + 1).coerceAtMost((shown.size - 1).coerceAtLeast(0))
                Key.DirectionUp -> chosen = (chosen - 1).coerceAtLeast(0)
                Key.Escape -> does.close()
                else -> return@onPreviewKeyEvent false
            }
            true
        },
    ) {
        Row(Modifier.fillMaxWidth().padding(start = 12.dp, end = 4.dp), Arrangement.spacedBy(4.dp), Alignment.CenterVertically) {
            Box(Modifier.weight(1f)) { FilterField(query, { query = it }, "Search snippets", focus) { shown.getOrNull(chosen)?.let(does.pick) } }
            IconAction(R.drawable.ic_x, "Close the snippets", goatty.text.c, onClick = does.close)
        }
        Topics(remember(all) { topics(all) }, topic, Modifier.padding(horizontal = 12.dp, vertical = 8.dp)) { topic = it }
        val state = setup?.state
        if (all.isEmpty() && state != SetupState.Ready) {
            if (state == null || state == SetupState.Loading) Waiting("Looking for snippets")
            else Empty(R.drawable.ic_braces, "No snippets here", (state as? SetupState.Failed)?.why ?: "They come from the host, which isn't connected.")
            return@Panel
        }
        // A list in the order one needs it: used last, one's own, then the rest.
        val recent = if (query.isBlank() && topic == null) shown.filter { it.recent != null }.sortedBy { it.recent }.take(4) else emptyList()
        LazyColumn(Modifier.weight(1f), list, PaddingValues(start = 12.dp, end = 12.dp, bottom = 12.dp)) {
            if (shown.isEmpty()) item { Empty(R.drawable.ic_search, "Nothing found") }
            if (query.isNotBlank()) {
                group(shown, { it.key }) { s -> Picked(s, shown.indexOf(s) == chosen, does) }
            } else {
                if (recent.isNotEmpty()) {
                    item("recent") { SectionTitle("Used last", Modifier.padding(bottom = 8.dp)) }
                    group(recent, { "recent ${it.key}" }) { Picked(it, false, does) }
                }
                for ((source, some) in (shown - recent.toSet()).groupBy { it.source }.entries.sortedBy { it.key != null }) {
                    item("title $source") { SectionTitle(source ?: "Yours", Modifier.padding(bottom = 8.dp)) }
                    group(some, { it.key }) { Picked(it, false, does) }
                }
            }
            if (state == SetupState.Ready) item("new") {
                Group(Modifier.padding(top = 14.dp)) {
                    Item("New snippet", icon = R.drawable.ic_plus, onClick = does.new)
                    does.saveTyped?.let { Item("Save what you typed", "As a snippet", R.drawable.ic_bookmark_plus, onClick = it) }
                }
            }
        }
    }
}

@Composable
private fun Picked(s: SnippetRow, chosen: Boolean, does: SnippetActions) {
    var menu by remember { mutableStateOf(false) }
    Box(if (chosen) Modifier.border(1.5.dp, goatty.accent.c, RoundedCornerShape(6.dp)) else Modifier) {
        SnippetItem(s, { does.pick(s) }, { menu = true }) {
            Box {
                IconAction(R.drawable.ic_ellipsis, "More for ${s.title}") { menu = true }
                Menu(menu, { menu = false }) {
                    fun then(what: (SnippetRow) -> Unit) = {
                        menu = false
                        what(s)
                    }
                    MenuItem("Copy", R.drawable.ic_copy, onClick = then(does.copy))
                    MenuItem(if (s.source == null) "Change it" else "Make your own version", R.drawable.ic_pencil, onClick = then(does.edit))
                    MenuItem("Put on the key bar", R.drawable.ic_command, onClick = then(does.pin))
                }
            }
        }
    }
}

// ---- filling in ----

/** The blanks of a command, one after the other. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun FillPanel(
    f: FillingInterface,
    /** Where the terminal is, for the host's suggestions. */
    cwd: String?,
    most: Dp,
    onBack: () -> Unit = {},
    onClose: () -> Unit = {},
    startAt: Int = 0,
    onPlace: (Map<String, String>, run: Boolean) -> Unit = { _, _ -> },
) {
    val answers = remember(f) { mutableStateMapOf<String, String>() }
    val fields = f.fields(answers.toMap())
    // What's filled in from the start.
    for (x in fields) if (x.id !in answers) answers[x.id] = if (x.kind == BlankKind.FLAG) x.default.ifEmpty { "no" } else x.default
    var at by remember(f) { mutableIntStateOf(startAt) }
    if (fields.isEmpty()) return
    val field = fields[at.coerceIn(fields.indices)]
    val last = at >= fields.lastIndex
    val now = answers[field.id].orEmpty()
    val problem = f.check(field.id, now)
    val fine = fields.all { f.check(it.id, answers[it.id].orEmpty()) == null }
    /** The field was left with something wrong in it, which is the time to say so. */
    var said by remember(field.id) { mutableStateOf(false) }
    val snippet = f.isSnippet()
    // The buttons change when the last blank comes. A tap meant for "Next" mustn't insert.
    var settled by remember(f) { mutableStateOf(true) }
    LaunchedEffect(last) {
        settled = !last || fields.size == 1
        if (!settled) delay(400)
        settled = true
    }
    val place = { run: Boolean -> if (settled) onPlace(answers.toMap(), run) }
    val next: () -> Unit = { if (problem != null) said = true else if (!last) at++ else if (fine) onPlace(answers.toMap(), false) }
    BackHandler { if (at > 0) at-- else onBack() }

    Panel(Modifier.heightIn(max = most)) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            IconAction(R.drawable.ic_arrow_left, "Back", goatty.text.c) { if (at > 0) at-- else onBack() }
            Text(f.title(), Modifier.weight(1f).semantics { heading() }, goatty.text.c, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (fields.size > 1) Text("${at + 1} of ${fields.size}", Modifier.padding(horizontal = 6.dp), goatty.muted.c, style = MaterialTheme.typography.labelLarge)
            IconAction(R.drawable.ic_x, "Close", goatty.text.c, onClick = onClose)
        }
        Box(Modifier.fillMaxWidth().padding(horizontal = 12.dp).clip(MaterialTheme.shapes.medium).background(goatty.inset.c).padding(12.dp, 10.dp)) {
            CommandLine(f.preview(answers.toMap(), field.id), lines = 3) { id -> fields.indexOfFirst { it.id == id }.let { if (it >= 0) at = it } }
        }
        androidx.compose.runtime.key(field.id) {
            Answer(f, field, answers.toMap(), now, cwd, problem.takeIf { said }, last, onChange = {
                said = false
                answers[field.id] = it
            }, onNext = next, onPicked = {
                answers[field.id] = it
                if (!last) at++
            })
        }
        Row(Modifier.fillMaxWidth().padding(12.dp, 8.dp, 12.dp, 10.dp), Arrangement.spacedBy(8.dp)) {
            when {
                !snippet -> {
                    if (!last) QuietButton("Next", R.drawable.ic_arrow_right, Modifier.weight(1f), onClick = next)
                    PrimaryButton("Run", R.drawable.ic_play, Modifier.weight(1f), fine) { place(true) }
                }
                !last -> {
                    QuietButton("Insert", R.drawable.ic_text_cursor_input, Modifier.weight(1f), enabled = fine) { place(false) }
                    PrimaryButton("Next", R.drawable.ic_arrow_right, Modifier.weight(1f), problem == null, onClick = next)
                }
                else -> {
                    // What deletes something is read once more at the prompt.
                    if (!f.deletes()) QuietButton("Run", R.drawable.ic_play, Modifier.weight(1f), enabled = fine) { place(true) }
                    PrimaryButton("Insert", R.drawable.ic_text_cursor_input, Modifier.weight(1f), fine) { place(false) }
                }
            }
        }
    }
}

@Composable
private fun ColumnScope.Answer(
    f: FillingInterface, field: FillField, answers: Map<String, String>, now: String, cwd: String?, problem: String?, last: Boolean,
    onChange: (String) -> Unit, onNext: () -> Unit, onPicked: (String) -> Unit,
) {
    val fixed = field.kind == BlankKind.FLAG || field.choices.isNotEmpty()
    val offered by produceState<Suggested?>(null, field.id) {
        if (fixed) return@produceState
        // It may still be looking.
        for (wait in listOf(600L, 1200L, 2500L, 5000L, 0L)) {
            value = withContext(Dispatchers.IO) { runCatching { f.suggest(field.id, answers - field.id, cwd) }.getOrNull() } ?: return@produceState
            if (value?.pending != true || wait == 0L) return@produceState
            delay(wait)
        }
    }
    val waiting = field.suggests && offered == null || offered?.pending == true
    Column(Modifier.padding(start = 16.dp, end = 16.dp, top = 12.dp), Arrangement.spacedBy(2.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(field.label, color = goatty.text.c, style = MaterialTheme.typography.titleSmall)
            if (field.optional) Text("may stay empty", color = goatty.faint.c, style = MaterialTheme.typography.bodySmall)
        }
        if (field.help.isNotBlank()) Text(field.help, color = goatty.muted.c, style = MaterialTheme.typography.bodySmall)
    }
    if (field.kind == BlankKind.FLAG) {
        Group(Modifier.padding(12.dp, 8.dp)) {
            for ((value, label) in listOf("yes" to "Yes", "no" to "No")) ChoiceItem(label, null, now == value) { onPicked(value) }
        }
        return
    }
    // Several values are put together below; what's typed then only looks for them.
    val several = field.multiple && (field.choices.isNotEmpty() || field.suggests)
    val picked = now.split('\n').filter { it.isNotEmpty() }
    var typed by remember { mutableStateOf(TextFieldValue(if (several) "" else now, TextRange(0, if (several) 0 else now.length))) }
    if (field.choices.isEmpty()) {
        val focus = remember { FocusRequester() }
        // What can only be picked needs no keyboard.
        LaunchedEffect(Unit) { if (!field.strict) focus.requestFocus() }
        Row(
            Modifier.fillMaxWidth().padding(12.dp, 8.dp, 12.dp, 0.dp).clip(MaterialTheme.shapes.medium).background(goatty.field.c)
                .border(1.dp, if (problem != null) goatty.danger.c else goatty.accent.c, MaterialTheme.shapes.medium).heightIn(min = 50.dp).padding(start = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(Modifier.weight(1f).padding(vertical = 8.dp), Alignment.CenterStart) {
                if (typed.text.isEmpty()) Text(if (field.strict || several) "Search" else field.placeholder, color = goatty.faint.c, style = MaterialTheme.typography.bodyLarge, maxLines = 1)
                val lines = field.multiple && !several
                BasicTextField(
                    typed, { new ->
                        val changed = new.text != typed.text
                        typed = new
                        if (changed && !several) onChange(new.text)
                    },
                    Modifier.fillMaxWidth().focusRequester(focus).semantics { contentDescription = field.label },
                    textStyle = MaterialTheme.typography.bodyLarge.copy(color = goatty.text.c, fontFamily = Mono), cursorBrush = SolidColor(goatty.accent.c), singleLine = !lines, maxLines = if (lines) 4 else 1,
                    keyboardOptions = KeyboardOptions(
                        KeyboardCapitalization.None, autoCorrectEnabled = false,
                        when (field.kind) {
                            BlankKind.INTEGER -> KeyboardType.Number
                            BlankKind.NUMBER -> KeyboardType.Decimal
                            BlankKind.PATH, BlankKind.FOLDER -> KeyboardType.Uri
                            else -> KeyboardType.Text
                        },
                        if (lines) ImeAction.Default else if (last) ImeAction.Done else ImeAction.Next,
                    ),
                    keyboardActions = KeyboardActions {
                        val t = typed.text.trim()
                        if (several && t.isNotEmpty() && !field.strict) {
                            onChange((picked + t).distinct().joinToString("\n"))
                            typed = TextFieldValue()
                        } else {
                            onNext()
                        }
                    },
                )
            }
            if (typed.text.isNotEmpty()) IconAction(R.drawable.ic_x, "Clear") {
                typed = TextFieldValue()
                if (!several) onChange("")
            }
        }
    }
    val note = problem ?: offered?.note
    if (note != null) Text(note, Modifier.padding(16.dp, 6.dp, 16.dp, 0.dp), if (problem != null) goatty.dangerTone.text.c else goatty.muted.c, style = MaterialTheme.typography.bodySmall)
    if (waiting) return Waiting("Looking on the host")
    val all: List<Suggestion> = field.choices.ifEmpty { offered?.items.orEmpty() }
    // Until something else was typed, everything is still possible.
    val look = typed.text.trim().takeIf { t -> t != field.default && all.none { it.value == t } }.orEmpty()
    val rows = all.filter { look.isEmpty() || look.lowercase() in "${it.value} ${it.label.orEmpty()} ${it.detail.orEmpty()}".lowercase() }
    if (rows.isEmpty()) return
    LazyColumn(Modifier.weight(1f, fill = false).padding(top = 8.dp), contentPadding = PaddingValues(horizontal = 12.dp)) {
        group(rows, { it.value }) { r ->
            val on = if (several) r.value in picked else r.value == now
            val tap = {
                if (several) onChange((if (on) picked - r.value else picked + r.value).joinToString("\n"))
                else {
                    typed = TextFieldValue(r.value, TextRange(r.value.length))
                    onPicked(r.value)
                }
            }
            Item(r.label ?: r.value, r.detail, on = on, detailLines = 1, onClick = tap, trailing = if (several) ({ Checkbox(on, { tap() }) }) else null)
        }
    }
}
