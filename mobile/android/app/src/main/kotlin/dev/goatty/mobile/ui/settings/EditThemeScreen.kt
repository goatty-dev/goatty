package dev.goatty.mobile.ui.settings

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Slider
import androidx.compose.material3.Text
import androidx.compose.material3.rememberSliderState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import dev.goatty.mobile.R
import dev.goatty.mobile.core.ThemeDraft
import dev.goatty.mobile.core.ThemeSlot
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.core.parseColor
import dev.goatty.mobile.core.themeSlots
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Field
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Mono
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.PlainText
import dev.goatty.mobile.ui.setup.EditorPage
import dev.goatty.mobile.ui.terminal.share

@Composable
fun EditThemeScreen(state: AppState, id: String) {
    val app = state.core.app
    val context = LocalContext.current
    val start = remember { runCatching { app.themeDraft(id) }.getOrNull() } ?: return
    var draft by remember { mutableStateOf(start) }
    EditThemePage(
        draft, draft != start, { state.back() }, { draft = it }, onShare = { app.exportTheme(id)?.let { context.share(it) }; Unit }.takeIf { start.id.isNotEmpty() },
        onDelete = {
            state.run({
                app.deleteTheme(id)
                state.core.reread(Topic.SETTINGS)
            }, { state.back() })
        }.takeIf { start.id.isNotEmpty() },
    ) {
        state.run({
            val made = app.saveTheme(draft)
            // One works on what one looks at.
            state.core.change { s ->
                when (id) {
                    s.theme.takeIf { !s.followSystem } -> s.copy(theme = made)
                    s.themeLight.takeIf { s.followSystem } -> s.copy(themeLight = made)
                    else -> if (s.followSystem) s.copy(themeDark = made) else s.copy(theme = made)
                }
            }
        }, { state.back() })
    }
}

@Composable
fun EditThemePage(d: ThemeDraft, changed: Boolean, onBack: () -> Unit = {}, onChange: (ThemeDraft) -> Unit = {}, onShare: (() -> Unit)? = null, onDelete: (() -> Unit)? = null, onSave: () -> Unit = {}) {
    val slots = remember(d.colors) { themeSlots(d.colors) }
    var picking by remember { mutableStateOf<Int?>(null) }
    EditorPage(if (d.id.isEmpty()) "Your own theme" else "Change theme", changed, "Give it a name first".takeIf { d.name.isBlank() }, onBack, onSave, onDelete, d.name, actions = { if (onShare != null) IconAction(R.drawable.ic_upload, "Share", onClick = onShare) }) {
        ThemePicture(slots)
        Field(d.name, { onChange(d.copy(name = it)) }, "Name")
        // Text and background first, then the 16 colors programs name.
        val named = slots.indices.filter { !slots[it].label.isAnsi() }
        for ((title, some) in listOf("Terminal" to named, "Colors of programs" to slots.indices - named.toSet())) {
            if (some.isEmpty()) continue
            SectionTitle(title)
            Group {
                for (i in some) Item(slots[i].label, if (slots[i].hardToRead) "Hard to read" else null, leading = {
                    Box(Modifier.size(30.dp).clip(MaterialTheme.shapes.small).background(slots[i].color.c).border(1.dp, goatty.border.c, MaterialTheme.shapes.small))
                }, onClick = { picking = i }, trailing = {
                    if (slots[i].hardToRead) Glyph(R.drawable.ic_triangle_alert, null, 16.dp, goatty.warning.c)
                    Text(slots[i].color.hex(), Modifier.padding(end = 6.dp), goatty.muted.c, fontFamily = Mono, style = MaterialTheme.typography.bodyMedium)
                })
            }
        }
    }
    picking?.let { i ->
        ColorDialog(slots[i].label, slots[i].color, { picking = null }) { new ->
            picking = null
            onChange(d.copy(colors = d.colors.mapIndexed { j, c -> if (j == i) new else c }))
        }
    }
}

private val ANSI = listOf("black", "red", "green", "yellow", "blue", "magenta", "cyan", "white")
private fun String.isAnsi() = ANSI.any { it in lowercase() }

private fun UInt.hex() = "#%06x".format(toInt() and 0xffffff)

@Composable
private fun ThemePicture(slots: List<ThemeSlot>) {
    fun of(name: String) = slots.find { it.label.equals(name, true) }?.color?.c
    val (back, text) = (of("Background") ?: goatty.terminal[17].c) to (of("Foreground") ?: of("Text") ?: goatty.terminal[16].c)
    val ansi = slots.filter { it.label.isAnsi() }.map { it.color.c }
    val shape = MaterialTheme.shapes.large
    Column(Modifier.fillMaxWidth().clip(shape).background(back).border(1.dp, goatty.border.c, shape).padding(16.dp), Arrangement.spacedBy(8.dp)) {
        Row {
            Text("~/code ", color = ansi.getOrNull(4) ?: text, fontFamily = Mono)
            Text("cargo test", color = text, fontFamily = Mono)
        }
        Row {
            Text("ok ", color = ansi.getOrNull(2) ?: text, fontFamily = Mono)
            Text("12 passed ", color = text, fontFamily = Mono)
            Text("1 failed", color = ansi.getOrNull(1) ?: text, fontFamily = Mono)
        }
        for (row in ansi.chunked(8)) Row(horizontalArrangement = Arrangement.spacedBy(5.dp)) { for (c in row) Box(Modifier.weight(1f).height(14.dp).clip(MaterialTheme.shapes.extraSmall).background(c)) }
    }
}

/** A color by its hue, or as somebody wrote it down. */
@Composable
fun ColorDialog(title: String, start: UInt, onDismiss: () -> Unit, onPick: (UInt) -> Unit) {
    var picked by remember { mutableStateOf<UInt?>(start) }
    Ask(title, "Use it", { picked?.let(onPick) }, onDismiss, enabled = picked != null) { ColorBars(start) { picked = it } }
}

/** Slid or written. [onChange] gets nothing while what's written isn't a color. */
@Composable
fun ColorBars(start: UInt, onChange: (UInt?) -> Unit) {
    val hsv = remember { FloatArray(3).also { android.graphics.Color.colorToHSV(start.toInt(), it) } }
    var hue by remember { mutableStateOf(hsv[0]) }
    var full by remember { mutableStateOf(hsv[1]) }
    var light by remember { mutableStateOf(hsv[2]) }
    var text by remember { mutableStateOf(start.hex()) }
    fun now() = android.graphics.Color.HSVToColor(floatArrayOf(hue, full, light)).toUInt()
    fun take(c: UInt) {
        android.graphics.Color.colorToHSV(c.toInt(), hsv)
        // Gray has no hue: the last one stays.
        if (hsv[1] > 0f) hue = hsv[0]
        full = hsv[1]
        light = hsv[2]
    }
    fun slid(change: () -> Unit) {
        parseColor(text)?.let { if (it != now()) take(it) }
        change()
        text = now().hex()
        onChange(now())
    }
    val typed = parseColor(text)
    Row(Modifier.fillMaxWidth().height(56.dp).clip(MaterialTheme.shapes.medium)) {
        Box(Modifier.weight(1f).height(56.dp).background(start.c))
        Box(Modifier.weight(1f).height(56.dp).background((typed ?: now()).c))
    }
    Bar("Hue", hue / 360f, List(7) { Color.hsv(it * 60f % 360f, 1f, 1f) }) { slid { hue = it * 360f } }
    Bar("Strength", full, listOf(Color.hsv(hue % 360f, 0f, light), Color.hsv(hue % 360f, 1f, light))) { slid { full = it } }
    Bar("Brightness", light, listOf(Color.Black, Color.hsv(hue % 360f, full, 1f))) { slid { light = it } }
    Field(text, {
        text = it
        val c = parseColor(it)
        onChange(c)
        // Three or four digits may be the start of six: the bars wait.
        if (c != null && it.trim().removePrefix("#").length >= 6) take(c)
    }, "Written", placeholder = "#89b4fa", error = if (typed == null) "Not a color" else null, mono = true, keyboard = PlainText)
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Bar(name: String, at: Float, colors: List<Color>, onChange: (Float) -> Unit) {
    val slider = rememberSliderState(at, trackRange = 0f..1f)
    // Not in every composition: it rounds what it gets, and would never come to rest.
    LaunchedEffect(at) { slider.value = at.coerceIn(0f, 1f) }
    Column {
        Text(name, color = goatty.muted.c, style = MaterialTheme.typography.bodySmall)
        Slider(slider, onChange, Modifier.fillMaxWidth().semantics { contentDescription = name }, track = {
            Box(Modifier.fillMaxWidth().height(12.dp).clip(MaterialTheme.shapes.small).background(androidx.compose.ui.graphics.Brush.horizontalGradient(colors)))
        }, thumb = { Box(Modifier.width(8.dp).height(28.dp).clip(MaterialTheme.shapes.small).background(goatty.text.c)) })
    }
}
