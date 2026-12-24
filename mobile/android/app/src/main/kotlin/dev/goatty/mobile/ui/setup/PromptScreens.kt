package dev.goatty.mobile.ui.setup

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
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
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.goatty.mobile.R
import dev.goatty.mobile.core.HostSetup
import dev.goatty.mobile.core.PromptControl
import dev.goatty.mobile.core.PromptLine
import dev.goatty.mobile.core.PromptLook
import dev.goatty.mobile.core.PromptModule
import dev.goatty.mobile.core.PromptRow
import dev.goatty.mobile.core.PromptSetup
import dev.goatty.mobile.core.PromptSpan
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.ChoiceRow
import dev.goatty.mobile.ui.Aimed
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.LocalAim
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Leads
import dev.goatty.mobile.ui.Menu
import dev.goatty.mobile.ui.MenuItem
import dev.goatty.mobile.ui.Mono
import dev.goatty.mobile.ui.Option
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.SwitchItem
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.More
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** The prompt as the settings have it now, drawn by the core. */
@Composable
private fun rememberPrompt(state: AppState, s: HostSetup): PromptSetup? {
    val p by produceState<PromptSetup?>(null, s) { value = withContext(Dispatchers.Default) { state.core.app.prompt(s.hostId) } }
    return p
}

@Composable
fun PromptScreen(state: AppState) {
    val (_, setup) = rememberSetup(state)
    val prompt = setup?.let { rememberPrompt(state, it) }
    // What one changes stays in sight.
    HostPage(state, "Prompt", about = listOf("prompt."), top = prompt?.picture?.takeIf { it.isNotEmpty() }?.let { { Picture(it) } }) { s ->
        if (!s.config.managed) return@HostPage Body("Your shell brings its own prompt. Switch on goatty's setup on the Shell page to choose one here.", goatty.muted.c)
        PromptPage(prompt ?: return@HostPage, onParts = { state.go(Screen.PromptParts) }) { key, value -> state.edit { state.core.app.setPrompt(s.hostId, key, value) } }
    }
}

@Composable
fun PromptPage(p: PromptSetup, onParts: () -> Unit = {}, onSet: (String, String) -> Unit = { _, _ -> }) {
    Group { PromptSetting(p.engine, onSet) }
    if (p.looks.isNotEmpty()) {
        SectionTitle("Look")
        Row(Modifier.horizontalScroll(rememberScrollState()), Arrangement.spacedBy(10.dp)) { for (l in p.looks) Look(l) { onSet("look", l.id) } }
    }
    if (p.contents.isNotEmpty()) {
        SectionTitle("Content")
        Group {
            val chosen = p.contents.find { it.chosen }
            val own = Option("", "Your choice")
            ChoiceRow("Show", p.contents.map { Option(it.id, it.label, it.detail) } + if (chosen == null) listOf(own) else emptyList(), chosen?.id ?: "") { if (it.isNotEmpty()) onSet("content", it) }
            Item("Parts and their order", "What it shows, and where", R.drawable.ic_sliders, onClick = onParts, trailing = { Leads() })
        }
    }
    for (section in p.sections) {
        SectionTitle(section.title)
        Group { for (r in section.rows) PromptSetting(r, onSet) }
    }
    if (p.engine.control.let { it is PromptControl.Pick && it.value == "own" }) Body("Change it in ~/.config/starship.toml on the host.", goatty.muted.c)
}

@Composable
private fun PromptSetting(r: PromptRow, onSet: (String, String) -> Unit) = Aimed(r.label) {
    when (val c = r.control) {
        is PromptControl.Switch -> SwitchItem(r.label, r.detail.ifBlank { null }, c.on) { onSet(r.key, it.toString()) }
        is PromptControl.Pick -> ChoiceRow(r.label, c.options.map { Option(it.value, it.label, it.detail.ifBlank { null }) }, c.value) { onSet(r.key, it) }
    }
}

@Composable
private fun Look(l: PromptLook, onPick: () -> Unit) {
    val shape = MaterialTheme.shapes.large
    Column(
        Modifier.width(290.dp).clip(shape).background(goatty.card.c).border(if (l.chosen) 2.dp else 1.dp, if (l.chosen) goatty.accent.c else goatty.border.c, shape)
            .selectable(l.chosen, role = Role.RadioButton, onClick = onPick).padding(10.dp),
        Arrangement.spacedBy(8.dp),
    ) {
        Box(Modifier.fillMaxWidth().heightIn(min = 62.dp).clip(MaterialTheme.shapes.small).background(goatty.terminal[17].c).padding(8.dp), Alignment.CenterStart) { Lines(l.lines, 11f) }
        Row(Modifier.padding(horizontal = 4.dp), Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(l.label, color = if (l.chosen) goatty.accentText.c else goatty.text.c, style = MaterialTheme.typography.titleSmall)
                Text(l.detail, color = goatty.muted.c, style = MaterialTheme.typography.bodySmall, maxLines = 1)
            }
            if (l.chosen) Glyph(R.drawable.ic_check, null, 18.dp, goatty.accentText.c)
        }
    }
}

/** The prompt in a piece of terminal. */
@Composable
fun Picture(lines: List<PromptLine>) {
    val shape = MaterialTheme.shapes.large
    Box(Modifier.fillMaxWidth().clip(shape).background(goatty.terminal[17].c).border(1.dp, goatty.border.c, shape).padding(14.dp, 12.dp)) { Lines(lines, 14f, 12f) }
}

/** As large as [most], or as small as the longest line needs. Smaller than [least] it scrolls sideways instead. */
@Composable
private fun Lines(lines: List<PromptLine>, most: Float, least: Float = 5f) = BoxWithConstraints(Modifier.fillMaxWidth().clearAndSetSemantics { }) {
    val longest = lines.maxOfOrNull { l -> l.spans.sumOf { s -> if (s.fill) 1 else s.text.codePointCount(0, s.text.length) } } ?: 1
    val room = with(LocalDensity.current) { maxWidth.toSp().value }
    // A cell of the font is six tenths as wide as it's high.
    val stretches = lines.any { l -> l.spans.any { it.fill } }
    val size = (room / (longest.coerceAtLeast(1) * 0.605f)).coerceIn(if (stretches) 5f else least, most)
    val style = TextStyle(fontFamily = Mono, fontSize = size.sp, lineHeight = (size * 1.32f).sp)
    Column(if (stretches) Modifier else Modifier.horizontalScroll(rememberScrollState())) {
        for (l in lines) {
            Row(if (!stretches) Modifier else Modifier.fillMaxWidth()) {
                // Pieces with something that stretches between them.
                var piece = mutableListOf<PromptSpan>()
                for (s in l.spans) {
                    if (!s.fill) {
                        piece += s
                        continue
                    }
                    if (piece.isNotEmpty()) Spans(piece, style)
                    piece = mutableListOf()
                    Text(s.text.ifEmpty { " " }.repeat(120), Modifier.weight(1f), s.color.c, style = style, maxLines = 1, softWrap = false)
                }
                if (piece.isNotEmpty()) Spans(piece, style)
            }
        }
    }
}

@Composable
private fun Spans(spans: List<PromptSpan>, style: TextStyle) = Text(
    buildAnnotatedString {
        for (s in spans) withStyle(SpanStyle(s.color.c, background = s.background?.c ?: Color.Unspecified, fontWeight = if (s.bold) FontWeight.Bold else null)) { append(s.text) }
    },
    style = style, maxLines = 1, softWrap = false,
)

// ---- its parts ----

@Composable
fun PromptPartsScreen(state: AppState) {
    val (_, setup) = rememberSetup(state)
    val prompt = setup?.let { rememberPrompt(state, it) }
    HostPage(state, "Parts and their order", inner = true, top = prompt?.picture?.takeIf { it.isNotEmpty() }?.let { { Picture(it) } }) { s ->
        PromptPartsPage(prompt ?: return@HostPage) { key, value -> state.edit { state.core.app.setPrompt(s.hostId, key, value) } }
    }
}

@Composable
fun PromptPartsPage(p: PromptSetup, onSet: (String, String) -> Unit = { _, _ -> }) {
    val by = p.modules.associateBy { it.id }
    val aimed = LocalAim.current.at
    var open by rememberSaveable { mutableStateOf("") }
    LaunchedEffect(aimed) { p.modules.find { !it.everyday && it.label == aimed }?.let { open = it.group } }
    for ((title, ids) in listOf("On the left" to p.left, "On the right" to p.right)) {
        val some = ids.mapNotNull { by[it] }.filter { it.on && it.everyday }
        if (some.isEmpty()) continue
        SectionTitle(title)
        Group { some.forEachIndexed { i, m -> Aimed(m.label) { Part(m, i > 0, i < some.lastIndex, onSet) } } }
    }
    p.modules.filter { !it.on && it.everyday }.ifEmpty { null }?.let { some ->
        SectionTitle("Hidden")
        Group { for (m in some) Aimed(m.label) { SwitchItem(m.label, m.sample, false) { onSet("module.${m.id}", "true") } } }
    }
    SectionTitle("Where a folder is about them")
    for ((group, some) in p.modules.filter { !it.everyday }.groupBy { it.group }) Group {
        val here = open == group
        Item(group, "${some.count { it.on }} of ${some.size} shown", onClick = { open = if (here) "" else group }, trailing = {
            Glyph(if (here) R.drawable.ic_chevron_up else R.drawable.ic_chevron_down, null, 18.dp, goatty.faint.c)
        })
        if (here) for (m in some) Aimed(m.label) { SwitchItem(m.label, m.sample, m.on) { onSet("module.${m.id}", it.toString()) } }
    }
}

@Composable
private fun Part(m: PromptModule, up: Boolean, down: Boolean, onSet: (String, String) -> Unit) {
    var menu by remember { mutableStateOf(false) }
    Item(m.label, m.sample, onClick = { menu = true }, trailing = {
        if (up) IconAction(R.drawable.ic_chevron_up, "Move ${m.label} forward") { onSet("move.${m.id}", "up") }
        Box {
            IconAction(R.drawable.ic_ellipsis, "More for ${m.label}") { menu = true }
            Menu(menu, { menu = false }) {
                fun then(key: String, value: String) = {
                    menu = false
                    onSet("$key.${m.id}", value)
                }
                if (up) MenuItem("Further to the front", R.drawable.ic_chevron_up, onClick = then("move", "up"))
                if (down) MenuItem("Further to the back", R.drawable.ic_chevron_down, onClick = then("move", "down"))
                if (m.right) MenuItem("To the left side", R.drawable.ic_arrow_left, onClick = then("side", "left")) else MenuItem("To the right side", R.drawable.ic_arrow_right, onClick = then("side", "right"))
                if (!m.fixed) MenuItem("Hide it", R.drawable.ic_eye_off, onClick = then("module", "false"))
            }
        }
    })
}
