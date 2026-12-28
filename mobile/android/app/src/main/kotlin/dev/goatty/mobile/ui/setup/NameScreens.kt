package dev.goatty.mobile.ui.setup

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import dev.goatty.mobile.R
import dev.goatty.mobile.core.AliasDraft
import dev.goatty.mobile.core.AliasRow
import dev.goatty.mobile.core.ExpansionCheck
import dev.goatty.mobile.core.ExpansionDraft
import dev.goatty.mobile.core.ExpansionRow
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Code
import dev.goatty.mobile.ui.Empty
import dev.goatty.mobile.ui.Flip
import dev.goatty.mobile.ui.Field
import dev.goatty.mobile.ui.FilterField
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Leads
import dev.goatty.mobile.ui.Mono
import dev.goatty.mobile.ui.Notice
import dev.goatty.mobile.ui.Option
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.SwitchItem
import dev.goatty.mobile.ui.below
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.PlainText
import dev.goatty.mobile.ui.settings.InlinePick
import dev.goatty.mobile.ui.settings.Words
import java.nio.file.Files

/*
 * Aliases and expansions: short words that stand for commands. They look and
 * work the same, the user's own first and those of each plugin after them.
 */

/** One such word. */
class ShortRow(val key: String, val short: String, val long: String, val about: String, val on: Boolean, /** Null: the user's own. */ val source: String?, val note: String? = null, val onOpen: () -> Unit, val onSwitch: (Boolean) -> Unit)

class ShortGroup(val title: String, val rows: List<ShortRow>)

/** The user's, then each plugin's. */
private fun grouped(rows: List<ShortRow>, own: String = "Yours"): List<ShortGroup> {
    val (mine, theirs) = rows.partition { it.source == null }
    return listOf(ShortGroup(own, mine)).filter { it.rows.isNotEmpty() } + theirs.groupBy { it.source!! }.map { (name, some) -> ShortGroup(name, some) }
}

/** The list with its search. [before] and [after] scroll with it. */
@Composable
fun ColumnScope.ShortList(groups: List<ShortGroup>, hint: String, start: String = "", before: @Composable () -> Unit = {}, after: @Composable () -> Unit = {}, empty: @Composable () -> Unit) {
    var query by rememberSaveable { mutableStateOf(start) }
    val many = groups.sumOf { it.rows.size } > 8
    if (many) FilterField(query, { query = it }, hint)
    val words = query.trim().lowercase()
    val fits = { r: ShortRow -> words.split(' ').all { w -> w in "${r.short} ${r.long} ${r.about} ${r.source}".lowercase() } }
    val shown = if (words.isEmpty() || !many) groups else groups.map { g -> ShortGroup(g.title, g.rows.filter(fits)) }.filter { it.rows.isNotEmpty() }
    LazyColumn(Modifier.weight(1f), contentPadding = below(80.dp)) {
        if (words.isEmpty()) item { before() }
        if (groups.isEmpty()) item { empty() }
        if (shown.isEmpty() && groups.isNotEmpty()) item { Empty(R.drawable.ic_search, "Nothing found") }
        for (g in shown) {
            item(g.title) { SectionTitle(g.title, Modifier.padding(bottom = 10.dp)) }
            group(g.rows, { "${g.title} ${it.key}" }) { r -> Short(r) }
        }
        if (words.isEmpty()) item { after() }
    }
}

@Composable
private fun Short(r: ShortRow) {
    Item(
        r.short, below = {
            Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(r.long, color = goatty.muted.c, fontFamily = Mono, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
                (r.note ?: r.about.ifBlank { null })?.let { Text(it, color = if (r.note != null) goatty.warningTone.text.c else goatty.faint.c, style = MaterialTheme.typography.bodySmall, maxLines = 1) }
            }
        },
        titleColor = if (r.on) goatty.text.c else goatty.muted.c, onClick = r.onOpen,
        trailing = { Flip(r.on, r.onSwitch, Modifier.semantics { contentDescription = r.short }) },
    )
}

// ---- aliases ----

@Composable
fun AliasesScreen(state: AppState) = HostPage(state, "Aliases", scroll = false, about = listOf("aliases.", "suffix_aliases."), actions = { IconAction(R.drawable.ic_plus, "New alias", goatty.text.c) { state.go(Screen.EditAlias(false, null)) } }) { s ->
    val app = state.core.app
    val rows = { all: List<AliasRow>, suffix: Boolean ->
        all.map { a ->
            val set = { on: Boolean -> state.edit { app.setAliasOn(s.hostId, suffix, a.plugin, a.name, on) } }
            ShortRow(
                "$suffix ${a.plugin} ${a.name}", if (suffix) ".${a.name}" else a.name, a.command, a.description, a.enabled, a.source, if (a.replaced && a.enabled) "Another one with this name is used" else null,
                onOpen = { if (a.source == null) state.go(Screen.EditAlias(suffix, a.name)) else set(!a.enabled) }, onSwitch = set,
            )
        }
    }
    val groups = grouped(rows(s.aliases, false)) + rows(s.suffixAliases, true).let { if (it.isEmpty()) emptyList() else listOf(ShortGroup("Open files by their ending", it)) }
    ShortList(groups, "Search aliases", after = {
        Column(Modifier.padding(top = 14.dp)) {
            Group {
                Item("Open files by their ending", "Type a file's name to open it", R.drawable.ic_file_text, onClick = { state.go(Screen.EditAlias(true, null)) }, trailing = { dev.goatty.mobile.ui.Glyph(R.drawable.ic_plus, null, 18.dp) })
                Item("Copy your aliases", "From your startup files", R.drawable.ic_copy, onClick = { state.go(Screen.FoundAliases) }, trailing = { Leads() })
            }
        }
    }) {
        Empty(R.drawable.ic_tag, "No aliases yet", "A short name for a command you type often.") { PrimaryButton("New alias", R.drawable.ic_plus) { state.go(Screen.EditAlias(false, null)) } }
    }
}

@Composable
fun EditAliasScreen(state: AppState, suffix: Boolean, name: String?) {
    val (_, setup) = rememberSetup(state)
    val host = setup?.hostId ?: return
    val old = remember(host) { (if (suffix) setup.suffixAliases else setup.aliases).find { it.name == name && it.source == null } }
    val start = remember { old?.let { AliasDraft(it.name, it.command, it.description, it.group, it.enabled) } ?: AliasDraft("", "", "", "", true) }
    var draft by remember { mutableStateOf(start) }
    val problem = remember(draft.name) { draft.name.ifBlank { null }?.let { state.core.app.aliasProblem(host, suffix, name, it) } }
    EditAliasPage(
        draft, suffix, name == null, draft != start, problem, { state.back() }, { draft = it },
        onDelete = { state.edit(done = { state.back() }) { state.core.app.deleteAlias(host, suffix, name!!) } },
    ) { state.edit(done = { state.back() }) { state.core.app.saveAlias(host, suffix, name, draft) } }
}

@Composable
fun EditAliasPage(d: AliasDraft, suffix: Boolean, new: Boolean, changed: Boolean, problem: String?, onBack: () -> Unit = {}, onChange: (AliasDraft) -> Unit = {}, onDelete: () -> Unit = {}, onSave: () -> Unit = {}) = EditorPage(
    if (suffix) "Files by their ending" else if (new) "New alias" else "Change alias", changed, if (d.name.isBlank()) (if (suffix) "Type the ending first" else "Type a name first") else if (d.command.isBlank()) "Type a command first" else problem, onBack, onSave,
    if (new) null else onDelete, d.name,
) {
    if (suffix) {
        Field(d.name, { onChange(d.copy(name = it)) }, "Ending", placeholder = "md", error = problem, mono = true, keyboard = PlainText)
        Field(d.command, { onChange(d.copy(command = it)) }, "Opens with", placeholder = "glow", hint = "The file goes after it.", mono = true, keyboard = PlainText)
        if (d.name.isNotBlank() && d.command.isNotBlank()) Becomes("notes.${d.name.trim().trimStart('.')}", "${d.command.trim()} notes.${d.name.trim().trimStart('.')}")
    } else {
        Field(d.name, { onChange(d.copy(name = it)) }, "Name", placeholder = "gs", error = problem, mono = true, keyboard = PlainText)
        Field(d.command, { onChange(d.copy(command = it)) }, "Command", placeholder = "git status", mono = true, keyboard = PlainText)
        Field(d.description, { onChange(d.copy(description = it)) }, "Description", hint = "Only if you want one.")
    }
}

/** What one types, and what comes of it. */
@Composable
private fun Becomes(typed: String, runs: String) {
    SectionTitle("What it does")
    Code("$typed\n$runs")
}

// ---- expansions ----

@Composable
fun ExpansionsScreen(state: AppState) = HostPage(state, "Expansions", scroll = false, about = listOf("expansions."), actions = { IconAction(R.drawable.ic_plus, "New expansion", goatty.text.c) { state.go(Screen.EditExpansion("", "")) } }) { s ->
    val app = state.core.app
    val rows = s.expansions.map { e: ExpansionRow ->
        ShortRow(
            "${e.plugin} ${e.id}", e.say, e.to, e.description, e.enabled, e.source,
            onOpen = { state.go(Screen.EditExpansion(e.plugin, e.id)) }, onSwitch = { on -> state.edit { app.setExpansionOn(s.hostId, e.plugin, e.id, on) } },
        )
    }
    ShortList(grouped(rows), "Search expansions", before = {
        Column {
            Group {
                SwitchItem("Expand as you type", "Space turns your words into a command", s.config.expansions) { on -> state.configure(s.hostId) { it.copy(expansions = on) } }
                if (s.config.expansions) SwitchItem("Show the command first", "Next to the words you typed", s.config.expansionHint) { on -> state.configure(s.hostId) { it.copy(expansionHint = on) } }
            }
        }
    }) {
        Empty(R.drawable.ic_replace, "No expansions yet", "Words like undo last commit that turn into the command.") { PrimaryButton("New expansion", R.drawable.ic_plus) { state.go(Screen.EditExpansion("", "")) } }
    }
}

@Composable
fun EditExpansionScreen(state: AppState, plugin: String, id: String) {
    val (_, setup) = rememberSetup(state)
    val host = setup?.hostId ?: return
    val app = state.core.app
    val new = ExpansionDraft("", "", "", "", null, true)
    val start = remember(host) { if (id.isEmpty()) new else runCatching { app.expansionDraft(host, plugin, id) }.getOrDefault(new) }
    var draft by remember { mutableStateOf(start) }
    val check = remember(draft) { app.checkExpansion(draft) }
    EditExpansionPage(
        draft, check, draft != start, { state.back() }, { draft = it },
        onDelete = { state.edit(done = { state.back() }) { app.deleteExpansion(host, id) } }.takeIf { draft.id.isNotEmpty() },
    ) {
        state.edit(done = { state.back() }) {
            app.saveExpansion(host, draft)
            // The user's takes the place of the plugin's.
            if (plugin.isNotEmpty()) app.setExpansionOn(host, plugin, id, false)
        }
    }
}

@Composable
fun EditExpansionPage(d: ExpansionDraft, check: ExpansionCheck, changed: Boolean, onBack: () -> Unit = {}, onChange: (ExpansionDraft) -> Unit = {}, onDelete: (() -> Unit)? = null, onSave: () -> Unit = {}) = EditorPage(
    if (d.id.isEmpty()) "New expansion" else "Change expansion", changed, if (d.say.isBlank()) "Type what you say first" else if (d.to.isBlank()) "Type what it becomes first" else check.sayProblem ?: check.toProblem, onBack, onSave, onDelete, d.say,
) {
    Field(d.say, { onChange(d.copy(say = it)) }, "Words", placeholder = "last {n} commits", hint = "A word in braces stands for whatever is typed there.", error = check.sayProblem, keyboard = PlainText)
    Field(d.to, { onChange(d.copy(to = it)) }, "Command", placeholder = "git log -n {n}", error = check.toProblem, mono = true, keyboard = PlainText)
    if (check.example.size == 2) Becomes(check.example[0], check.example[1])
    check.advice?.let { Notice(goatty.warningTone, it, null, R.drawable.ic_info) }
    Group {
        InlinePick("Where it counts", listOf(Option(null, "Automatic"), Option(true, "First words"), Option(false, "Anywhere")), d.atStart) { onChange(d.copy(atStart = it)) }
    }
    Field(d.description, { onChange(d.copy(description = it)) }, "Description", hint = "Only if you want one.")
}
