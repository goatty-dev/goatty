package dev.goatty.mobile.ui.setup

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import dev.goatty.mobile.R
import dev.goatty.mobile.core.BlankDraft
import dev.goatty.mobile.core.BlankKind
import dev.goatty.mobile.core.SetupState
import dev.goatty.mobile.core.SnippetCheck
import dev.goatty.mobile.core.SnippetDraft
import dev.goatty.mobile.core.SnippetRow
import dev.goatty.mobile.core.search
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.ChoiceRow
import dev.goatty.mobile.ui.Empty
import dev.goatty.mobile.ui.Field
import dev.goatty.mobile.ui.FilterField
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Menu
import dev.goatty.mobile.ui.MenuItem
import dev.goatty.mobile.ui.NameDialog
import dev.goatty.mobile.ui.Needs
import dev.goatty.mobile.ui.Notice
import dev.goatty.mobile.ui.Option
import dev.goatty.mobile.ui.Pill
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.Signs
import dev.goatty.mobile.ui.SwitchItem
import dev.goatty.mobile.ui.below
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.More
import dev.goatty.mobile.ui.hosts.PlainText
import dev.goatty.mobile.ui.settings.TextsRow
import dev.goatty.mobile.ui.settings.count
import dev.goatty.mobile.ui.terminal.share
import dev.goatty.mobile.ui.tile
import java.io.File

/** Its name for the key bar and shortcuts. */
val SnippetRow.action get() = "snippet.$plugin.$id"
val SnippetRow.key get() = "$plugin/$id"

/** Those that fit, the best first; without anything to look for, all of them. */
fun matching(all: List<SnippetRow>, query: String, topic: String?): List<SnippetRow> {
    val some = if (topic == null) all else all.filter { topic in it.tags }
    if (query.isBlank()) return some
    return search(query.trim(), some.map { s -> (listOf(s.title, s.line.joinToString("") { it.text }, s.description) + s.tags + s.words).filter { it.isNotBlank() }.joinToString("\n") }).map { some[it.index.toInt()] }
}

/** The topics there are, those with the most first. */
fun topics(all: List<SnippetRow>): List<String> = all.flatMap { it.tags }.groupingBy { it }.eachCount().entries.sortedWith(compareBy({ -it.value }, { it.key })).map { it.key }

@Composable
fun Topics(all: List<String>, chosen: String?, modifier: Modifier = Modifier, onPick: (String?) -> Unit) {
    if (all.size < 2) return
    Row(modifier.horizontalScroll(rememberScrollState()), Arrangement.spacedBy(6.dp)) {
        for (t in listOf<String?>(null) + all) {
            val on = t == chosen
            Box(
                Modifier.clip(MaterialTheme.shapes.small).background(if (on) goatty.accentSoft.c else goatty.control.c).selectable(on, role = Role.RadioButton) { onPick(if (on) null else t) }
                    .heightIn(min = 36.dp).padding(horizontal = 14.dp),
                Alignment.Center,
            ) { Text(t ?: "All", color = if (on) goatty.accentText.c else goatty.muted.c, style = MaterialTheme.typography.labelLarge) }
        }
    }
}

/** One snippet in a list: what it's for, and its command below. */
@Composable
fun SnippetItem(s: SnippetRow, onClick: () -> Unit, onLongClick: (() -> Unit)? = null, trailing: @Composable () -> Unit = {}) {
    val off = !s.enabled || s.missing.isNotEmpty()
    Item(
        s.title, titleColor = if (off) goatty.muted.c else goatty.text.c, onClick = onClick, onLongClick = onLongClick,
        below = {
            CommandLine(s.line)
            when {
                s.missing.isNotEmpty() -> Text("Needs ${s.missing.joinToString()}", color = goatty.warningTone.text.c, style = MaterialTheme.typography.bodySmall)
                !s.enabled -> Text("Switched off", color = goatty.faint.c, style = MaterialTheme.typography.bodySmall)
            }
        },
        trailing = {
            if (s.deletes) Pill("Deletes", goatty.dangerTone)
            trailing()
        },
    )
}

@Composable
fun SnippetsScreen(state: AppState) {
    val context = LocalContext.current
    var menu by remember { mutableStateOf(false) }
    val import = rememberOpenText(state) { _, text ->
        val host = state.setupHost ?: return@rememberOpenText
        var n = 0u
        state.edit(done = { state.say(if (n == 0u) "Nothing new in it" else "Added ${count(n.toInt(), "snippet", "")}") }) { n = state.core.app.importSnippets(host, text) }
    }
    HostPage(state, "Snippets", scroll = false, about = listOf("snippets."), plain = true, actions = { s ->
        if (s.state != SetupState.Ready) return@HostPage
        IconAction(R.drawable.ic_plus, "New snippet", goatty.text.c) { state.go(Screen.EditSnippet("", "")) }
        Box {
            IconAction(R.drawable.ic_ellipsis, "More", goatty.text.c) { menu = true }
            Menu(menu, { menu = false }) {
                MenuItem("Share your snippets", R.drawable.ic_upload, enabled = s.snippets.any { it.source == null }) {
                    menu = false
                    state.run({ state.core.app.exportSnippets(s.hostId) }, { context.share(it) })
                }
                MenuItem("Add from a file", R.drawable.ic_download) {
                    menu = false
                    import()
                }
            }
        }
    }) { s ->
        SnippetLibrary(s.snippets, s.state == SetupState.Ready, onNew = { state.go(Screen.EditSnippet("", "")) }) { state.go(Screen.EditSnippet(it.plugin, it.id)) }
    }
}

@Composable
fun ColumnScope.SnippetLibrary(all: List<SnippetRow>, editable: Boolean, onNew: () -> Unit = {}, onOpen: (SnippetRow) -> Unit = {}) {
    var query by rememberSaveable { mutableStateOf("") }
    var topic by rememberSaveable { mutableStateOf<String?>(null) }
    FilterField(query, { query = it }, "Search snippets")
    Topics(remember(all) { topics(all) }, topic) { topic = it }
    val shown = remember(all, query, topic) { matching(all, query, topic) }
    LazyColumn(Modifier.weight(1f), contentPadding = below(80.dp)) {
        if (editable && query.isBlank() && topic == null && all.none { it.source == null }) item {
            Empty(R.drawable.ic_braces, "None of your own yet", "Keep a command, with blanks for what changes.") { PrimaryButton("New snippet", R.drawable.ic_plus, onClick = onNew) }
        }
        if (shown.isEmpty()) item { Empty(R.drawable.ic_search, "Nothing found") }
        val open = { s: SnippetRow -> if (editable) onOpen(s) }
        if (query.isNotBlank()) group(shown, { it.key }) { SnippetItem(it, { open(it) }) }
        else for ((source, some) in shown.groupBy { it.source }.entries.sortedBy { it.key != null }) {
            item("title $source") { SectionTitle(source ?: "Yours", Modifier.padding(bottom = 10.dp)) }
            group(some, { it.key }) { SnippetItem(it, { open(it) }) }
        }
    }
}

// ---- writing one ----

@Composable
fun EditSnippetScreen(state: AppState, plugin: String, id: String, line: String) {
    val (_, setup) = rememberSetup(state)
    val host = setup?.hostId ?: return
    val app = state.core.app
    val start = remember(host) { if (id.isEmpty()) app.newSnippet(line) else runCatching { app.snippetDraft(host, plugin, id) }.getOrElse { app.newSnippet("") } }
    var draft by remember { mutableStateOf(start) }
    val check = remember(draft) { app.checkSnippet(host, draft) }
    EditSnippetPage(
        draft, check, draft != start || line.isNotEmpty(), topics(setup.snippets), { state.back() }, { draft = it },
        onDelete = { state.edit(done = { state.back() }) { app.deleteSnippet(host, id) } }.takeIf { draft.id.isNotEmpty() },
    ) {
        state.edit(done = { state.back() }) { app.saveSnippet(host, draft) }
    }
}

private val KINDS = listOf(
    Option(BlankKind.TEXT, "Text"), Option(BlankKind.CHOICE, "One of a list"), Option(BlankKind.INTEGER, "Whole number"), Option(BlankKind.NUMBER, "Number"),
    Option(BlankKind.PATH, "File"), Option(BlankKind.FOLDER, "Folder"), Option(BlankKind.FLAG, "Yes or no"),
)

@Composable
fun EditSnippetPage(
    d: SnippetDraft,
    check: SnippetCheck,
    changed: Boolean,
    /** Those there are, to pick from. */
    topics: List<String> = emptyList(),
    onBack: () -> Unit = {},
    onChange: (SnippetDraft) -> Unit = {},
    onDelete: (() -> Unit)? = null,
    onSave: () -> Unit = {},
) {
    /** Where the name of a new blank goes. */
    var adding by remember { mutableStateOf<((String) -> Unit)?>(null) }
    val add = { signs: Signs? ->
        val into = signs?.into
        adding = { name -> if (into != null) into("{$name}", 0) else onChange(d.copy(line = "${d.line.trimEnd()} {$name}".trimStart())) }
    }
    val wrong = when {
        check.fine -> null
        d.line.isBlank() -> "Type a command first"
        d.title.isBlank() -> "Give it a title first"
        else -> check.lineProblem ?: check.blankProblems.entries.firstOrNull()?.let { "${it.key}: ${it.value}" } ?: check.otherProblem ?: "Something is missing"
    }
    EditorPage(
        if (d.id.isNotEmpty()) "Change snippet" else if (d.fromId.isNotEmpty()) "Your own version" else "New snippet", changed, wrong, onBack, onSave, onDelete, d.title.ifBlank { "this snippet" },
        keys = { signs -> SignKey("Blank", R.drawable.ic_braces, "Add a blank") { add(signs) } },
    ) {
        if (d.id.isEmpty() && d.fromId.isNotEmpty()) Body("Saved with your snippets. The one it came from stays as it is.", goatty.muted.c)
        Field(
            d.line, { onChange(d.copy(line = it)) }, "Command", placeholder = "git switch {branch}", error = check.lineProblem, mono = true, lines = 2, keyboard = PlainText,
            hint = if (check.blanks.isEmpty()) "A word in braces is a blank to fill in." else null,
        )
        Row { QuietButton("Add a blank", R.drawable.ic_braces) { add(null) } }
        Field(d.title, { onChange(d.copy(title = it)) }, "Title", placeholder = "Switch to a branch")
        check.otherProblem?.let { Notice(goatty.warningTone, it, null, R.drawable.ic_triangle_alert) }
        if (check.blanks.isNotEmpty()) {
            SectionTitle("Blanks")
            for (b in check.blanks) key(b.id) {
                Blank(b, check.blankProblems[b.id]) { new -> onChange(d.copy(blanks = check.blanks.map { if (it.id == b.id) new else it })) }
            }
        }
        SectionTitle("To find it again")
        Field(d.description, { onChange(d.copy(description = it)) }, "Description", hint = "Only if you want one.")
        Group { TextsRow("Topics", null, "Add a topic", topics.firstOrNull() ?: "git", d.tags) { onChange(d.copy(tags = it)) } }
        if (d.id.isNotEmpty()) Group { SwitchItem("Show it in the terminal", "Off: it stays in this list only", d.enabled) { onChange(d.copy(enabled = it)) } }
    }
    adding?.let { put ->
        NameDialog("What goes into the blank?", "", "branch", "A word for it, like branch or file.", "Add", { adding = null }) { name ->
            adding = null
            val id = name.lowercase().map { if (it.isLetterOrDigit() && it.code < 128) it else '_' }.joinToString("").trim('_').replace(Regex("_+"), "_")
            if (id.isNotEmpty()) put(if (id[0].isDigit()) "_$id" else id)
        }
    }
}

@Composable
private fun key(id: Any, content: @Composable () -> Unit) = androidx.compose.runtime.key(id) { content() }

/** What can be said about one blank, folded away until somebody wants to. */
@Composable
private fun Blank(b: BlankDraft, problem: String?, onChange: (BlankDraft) -> Unit) {
    var open by rememberSaveable(b.id) { mutableStateOf(false) }
    val kind = KINDS.first { it.value == b.kind }.label
    val about = listOfNotNull(kind, b.default.ifBlank { null }?.let { "starts as $it" }, "may stay empty".takeIf { b.optional }, "suggestions".takeIf { b.suggest.isNotBlank() }).joinToString(", ")
    Group {
        Item(b.label, about, R.drawable.ic_braces, goatty.accentText.c, onClick = { open = !open }, trailing = {
            if (problem != null) Glyph(R.drawable.ic_triangle_alert, "Has a problem", 18.dp, goatty.warning.c)
            Glyph(if (open) R.drawable.ic_chevron_up else R.drawable.ic_chevron_down, null, 18.dp, goatty.faint.c)
        })
        AnimatedVisibility(open || problem != null) {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                ChoiceRow("What it is", KINDS, b.kind) { onChange(b.copy(kind = it)) }
                if (b.kind == BlankKind.CHOICE) TextsRow("The list", null, "Add one", "staging", b.choices) { onChange(b.copy(choices = it)) }
                Column(Modifier.fillMaxWidth().tile().padding(16.dp, 10.dp, 16.dp, 14.dp), Arrangement.spacedBy(10.dp)) {
                    if (problem != null) Body(problem, goatty.warningTone.text.c)
                    Field(b.label, { onChange(b.copy(label = it)) }, "Name to show")
                    if (b.kind == BlankKind.FLAG) Field(b.on, { onChange(b.copy(on = it)) }, "Text if yes", placeholder = "--force", mono = true, keyboard = PlainText)
                    else Field(b.default, { onChange(b.copy(default = it)) }, "Starts as", hint = "Filled in already, to be changed.", mono = true, keyboard = PlainText)
                    if (b.kind != BlankKind.FLAG && b.kind != BlankKind.CHOICE) {
                        Field(b.suggest, { onChange(b.copy(suggest = it)) }, "Suggestions from", placeholder = "git branch", hint = "A command on the host whose lines are offered.", mono = true, keyboard = PlainText)
                    }
                }
                if (b.kind != BlankKind.FLAG) SwitchItem("May stay empty", null, b.optional) { onChange(b.copy(optional = it)) }
            }
        }
    }
}
