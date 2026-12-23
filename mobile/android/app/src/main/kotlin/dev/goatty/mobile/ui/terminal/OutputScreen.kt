package dev.goatty.mobile.ui.terminal

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.FontFiles
import dev.goatty.mobile.core.Output
import dev.goatty.mobile.core.OutputCommand
import dev.goatty.mobile.core.OutputInterface
import dev.goatty.mobile.core.OutputLine
import dev.goatty.mobile.core.OutputMatch
import dev.goatty.mobile.core.OutputMatches
import dev.goatty.mobile.core.OutputQuery
import dev.goatty.mobile.core.UiColors
import dev.goatty.mobile.terminal.DisplayList
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Menu
import dev.goatty.mobile.ui.MenuItem
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.cleanCommand
import dev.goatty.mobile.ui.copy
import dev.goatty.mobile.ui.goatty
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private class Loaded(val output: OutputInterface, val commands: List<OutputCommand>, val lastCommand: Int?, val lines: Int)

/** Everything a terminal holds, or one command's output, to read, search and copy. */
@Composable
fun OutputScreen(state: AppState, paneId: ULong, last: Boolean, find: String?) {
    val settings by state.core.settings.collectAsStateWithLifecycle()
    val context = LocalContext.current
    val font = remember(settings.font, settings.fontFallbacks) { FontFamily(FontFiles.set(context, settings.font, settings.fontFallbacks).face(0)) }
    val loaded by produceState<Loaded?>(null, paneId) {
        value = withContext(Dispatchers.Default) {
            val o: Output = state.core.app.pane(paneId)?.output() ?: return@withContext null
            Loaded(o, o.commands(), o.lastCommand()?.toInt(), o.lineCount().toInt())
        }
    }
    val l = loaded
    if (l == null) {
        Page("Output", { state.back() }) { Spinner() }
        return
    }
    OutputPage(l.output, l.commands, l.lastCommand, l.lines, last, find, font, settings.fontSize, onBack = { state.back() }, onCopied = { state.say(it) })
}

@Composable
fun OutputPage(
    output: OutputInterface,
    commands: List<OutputCommand>,
    lastCommand: Int?,
    lines: Int,
    last: Boolean,
    find: String?,
    font: FontFamily,
    fontSize: Float,
    onBack: () -> Unit = {},
    onCopied: (String) -> Unit = {},
) {
    val context = LocalContext.current
    // Which command is shown on its own; null: everything.
    var only by rememberSaveable { mutableStateOf(if (last) lastCommand else null) }
    val shown = only?.let { commands.getOrNull(it) }
    // Said above the output, so the prompt it was typed at needn't be there. Not all of a long one fits.
    val command = remember(shown) { shown?.command?.takeIf { '\n' !in it.trim() }?.let(::cleanCommand) }
    val from = (if (command != null) shown?.outputStart else shown?.promptStart)?.toInt() ?: 0
    val to = (shown?.outputEnd?.toInt() ?: lines).coerceAtLeast(from)

    var searching by rememberSaveable { mutableStateOf(find != null) }
    var query by rememberSaveable { mutableStateOf(find.orEmpty()) }
    var case by rememberSaveable { mutableStateOf(false) }
    var regex by rememberSaveable { mutableStateOf(false) }
    var found by remember { mutableStateOf(OutputMatches(emptyList(), false, null)) }
    var current by remember { mutableIntStateOf(0) }
    var menu by remember { mutableStateOf(false) }
    var wrap by rememberSaveable { mutableStateOf(true) }
    val scope = rememberCoroutineScope()
    val list = rememberLazyListState(if (shown == null && find.isNullOrEmpty()) (to - from - 1).coerceAtLeast(0) else 0)

    LaunchedEffect(query, case, regex, only, searching) {
        if (!searching || query.isEmpty()) {
            found = OutputMatches(emptyList(), false, null)
            return@LaunchedEffect
        }
        delay(150)
        found = withContext(Dispatchers.Default) { output.search(OutputQuery(query, case, regex), from.toUInt(), to.toUInt()) }
        // The newest output is the most interesting one.
        current = found.matches.lastIndex.coerceAtLeast(0)
    }
    LaunchedEffect(current, found) {
        val m = found.matches.getOrNull(current) ?: return@LaunchedEffect
        list.scrollToItem((m.line.toInt() - from - 4).coerceAtLeast(0))
    }
    val byLine = remember(found) { found.matches.groupBy { it.line } }

    Page(
        "Output", onBack = onBack, scroll = false,
        actions = {
            if (commands.isNotEmpty()) {
                IconAction(R.drawable.ic_chevron_up, "Previous command", enabled = (only ?: commands.size) > 0) {
                    val at = (only ?: commands.size) - 1
                    only = at.coerceAtLeast(0)
                    scope.launch { list.scrollToItem(0) }
                }
                IconAction(R.drawable.ic_chevron_down, "Next command", enabled = only != null) {
                    val at = only!! + 1
                    only = at.takeIf { it < commands.size }
                    scope.launch { list.scrollToItem(0) }
                }
            }
            IconAction(R.drawable.ic_search, "Find", if (searching) goatty.accentText.c else goatty.muted.c) { searching = !searching }
            Box {
                IconAction(R.drawable.ic_ellipsis, "More") { menu = true }
                Menu(menu, { menu = false }) {
                    val text = { output.text((shown?.outputStart ?: 0u), to.toUInt()) }
                    MenuItem(if (shown == null) "Copy everything" else "Copy output", R.drawable.ic_copy) {
                        menu = false
                        val t = text()
                        context.copy(t)
                        onCopied("Copied ${t.length} characters")
                    }
                    MenuItem("Share", R.drawable.ic_upload) {
                        menu = false
                        context.share(text())
                    }
                    MenuItem(if (wrap) "Don't wrap long lines" else "Wrap long lines", R.drawable.ic_wrap_text) {
                        menu = false
                        wrap = !wrap
                    }
                }
            }
        },
        bottom = if (searching) {
            {
                SearchBar(
                    query, case, regex, found, current,
                    onQuery = { query = it }, onCase = { case = !case }, onRegex = { regex = !regex },
                    onMove = { by -> if (found.matches.isNotEmpty()) current = (current + by).mod(found.matches.size) },
                )
            }
        } else {
            null
        },
    ) {
        if (command != null) Text(
            command, Modifier.fillMaxWidth().background(goatty.card.c, MaterialTheme.shapes.medium).padding(horizontal = 14.dp, vertical = 10.dp).semantics { contentDescription = "Command: $command" },
            goatty.text.c, fontFamily = font, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis,
        )
        if (to <= from) {
            Body("There's no output here.", goatty.muted.c)
            return@Page
        }
        val colors = goatty
        val style = TextStyle(fontFamily = font, fontSize = fontSize.sp, lineHeight = (fontSize * 1.3f).sp, color = goatty.text.c)
        val side = if (wrap) Modifier else Modifier.horizontalScroll(rememberScrollState())
        SelectionContainer(Modifier.weight(1f)) {
            LazyColumn(Modifier.fillMaxSize().then(side), list) {
                items(to - from) { i ->
                    val n = from + i
                    val line = remember(output, n) { output.lines(n.toUInt(), 1u).firstOrNull() }
                    val matches = byLine[n.toUInt()].orEmpty()
                    val hot = found.matches.getOrNull(current)?.takeIf { it.line.toInt() == n }
                    Text(
                        remember(line, matches, hot, colors) { line?.styled(matches, hot, colors) ?: AnnotatedString("") },
                        if (line?.prompt == true) Modifier.background(goatty.surface.c) else Modifier, style = style, softWrap = wrap,
                    )
                }
            }
        }
    }
}

private fun OutputLine.styled(matches: List<OutputMatch>, hot: OutputMatch?, colors: UiColors): AnnotatedString = buildAnnotatedString {
    append(text.ifEmpty { " " })
    val end = text.length
    for (s in spans) {
        val bits = s.style.toInt()
        addStyle(
            SpanStyle(
                color = s.fg.c,
                background = s.bg?.c ?: androidx.compose.ui.graphics.Color.Unspecified,
                fontWeight = if (bits and DisplayList.BOLD != 0) FontWeight.Bold else null,
                fontStyle = if (bits and DisplayList.ITALIC != 0) FontStyle.Italic else null,
                textDecoration = listOfNotNull(
                    TextDecoration.Underline.takeIf { bits and (DisplayList.UNDERLINE or DisplayList.UNDERCURL) != 0 },
                    TextDecoration.LineThrough.takeIf { bits and DisplayList.STRIKE != 0 },
                ).takeIf { it.isNotEmpty() }?.let(TextDecoration::combine),
            ),
            s.start.toInt().coerceAtMost(end), s.end.toInt().coerceAtMost(end),
        )
    }
    for (m in matches) {
        val style = if (m == hot) SpanStyle(colors.onAccent.c, background = colors.accent.c) else SpanStyle(background = colors.accentSoft.c)
        addStyle(style, m.start.toInt().coerceAtMost(end), m.end.toInt().coerceAtMost(end))
    }
}

@Composable
private fun SearchBar(
    query: String,
    case: Boolean,
    regex: Boolean,
    found: OutputMatches,
    current: Int,
    onQuery: (String) -> Unit,
    onCase: () -> Unit,
    onRegex: () -> Unit,
    onMove: (Int) -> Unit,
) {
    val focused = remember { FocusRequester() }
    LaunchedEffect(Unit) { if (query.isEmpty()) focused.requestFocus() }
    Column {
        val says = when {
            found.error != null -> found.error!!
            query.isEmpty() -> ""
            found.matches.isEmpty() -> "Nothing found"
            else -> "${current + 1} of ${found.matches.size}" + if (found.more) "+" else ""
        }
        if (says.isNotEmpty()) {
            Text(
                says, Modifier.padding(start = 4.dp, bottom = 4.dp).semantics { liveRegion = LiveRegionMode.Polite },
                if (found.error != null) goatty.dangerTone.text.c else goatty.muted.c, style = MaterialTheme.typography.bodySmall,
            )
        }
        Row(Modifier.fillMaxWidth(), Arrangement.Start, Alignment.CenterVertically) {
            OutlinedTextField(
                query, onQuery, Modifier.weight(1f).focusRequester(focused), singleLine = true, shape = MaterialTheme.shapes.small,
                placeholder = { Text("Find", color = goatty.faint.c) },
                keyboardOptions = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions { onMove(-1) },
                trailingIcon = {
                    Row {
                        IconAction(R.drawable.ic_case_sensitive, "Match case", if (case) goatty.accentText.c else goatty.faint.c, onClick = onCase)
                        IconAction(R.drawable.ic_regex, "Regular expression", if (regex) goatty.accentText.c else goatty.faint.c, onClick = onRegex)
                    }
                },
            )
            IconAction(R.drawable.ic_chevron_up, "Previous match", enabled = found.matches.isNotEmpty()) { onMove(-1) }
            IconAction(R.drawable.ic_chevron_down, "Next match", enabled = found.matches.isNotEmpty()) { onMove(1) }
        }
    }
}
