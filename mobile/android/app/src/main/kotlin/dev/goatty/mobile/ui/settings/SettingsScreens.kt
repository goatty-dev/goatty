package dev.goatty.mobile.ui.settings

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.BuildConfig
import dev.goatty.mobile.R
import dev.goatty.mobile.core.ConfirmPaste
import dev.goatty.mobile.core.CtrlBackspaceSends
import dev.goatty.mobile.core.Cursor
import dev.goatty.mobile.core.FontFiles
import dev.goatty.mobile.core.InputMode
import dev.goatty.mobile.core.LinkMouse
import dev.goatty.mobile.core.LinkTap
import dev.goatty.mobile.core.MenuClick
import dev.goatty.mobile.core.Prediction
import dev.goatty.mobile.core.ProgramClipboard
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.core.ThemeChoice
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.Card
import dev.goatty.mobile.ui.ChoiceItem
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Line
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.SwitchItem
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.terminal.Drafts
import dev.goatty.mobile.ui.words
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlin.math.roundToInt

@Composable
fun SettingsScreen(state: AppState) {
    val settings by state.core.settings.collectAsStateWithLifecycle()
    val context = LocalContext.current
    val themes by produceState(emptyList<ThemeChoice>()) { value = withContext(Dispatchers.Default) { state.core.app.themes() } }
    SettingsPage(
        settings, themes.find { it.id == settings.theme }?.name ?: settings.theme,
        onBack = { state.back() }, onGo = { state.go(it) }, onChange = { f -> state.run({ state.core.change(f) }) },
        onForget = {
            Drafts(context).forgetHistory()
            state.say("Forgotten")
        },
    )
}

@Composable
fun SettingsPage(
    s: Settings,
    theme: String,
    onBack: () -> Unit = {},
    onGo: (Screen) -> Unit = {},
    onChange: ((Settings) -> Settings) -> Unit = {},
    onForget: () -> Unit = {},
) {
    Page("Settings", onBack) {
        SectionTitle("Look")
        Card {
            Item("Theme", if (s.followSystem) "Follows the phone" else theme, R.drawable.ic_palette, onClick = { onGo(Screen.Themes) })
            Line()
            Item("Font", s.font?.let(FontFiles::label) ?: "JetBrains Mono", R.drawable.ic_case_sensitive, onClick = { onGo(Screen.Fonts) })
            Line()
            Range("Text size", s.fontSize, 6f..32f, 1f, { trim(it) }) { v -> onChange { it.copy(fontSize = v) } }
            Range("Line height", s.lineHeight, 1f..2f, 0.05f, { "%.2f".format(it) }) { v -> onChange { it.copy(lineHeight = v) } }
            Range("Space around the text", s.padding, 0f..48f, 2f, { trim(it) }) { v -> onChange { it.copy(padding = v) } }
            Line()
            Pick("Cursor", s.cursor, listOf(Cursor.BLOCK to "Block", Cursor.BAR to "Bar", Cursor.UNDERLINE to "Underline")) { v -> onChange { it.copy(cursor = v) } }
            SwitchItem("Blinking cursor", on = s.cursorBlink) { v -> onChange { it.copy(cursorBlink = v) } }
            SwitchItem("Ligatures", "Draw -> and != as one sign, if the font can", s.ligatures) { v -> onChange { it.copy(ligatures = v) } }
        }
        SectionTitle("Typing")
        Card {
            Pick(
                "Keyboard", s.inputMode,
                listOf(
                    InputMode.DIRECT to "Keys: every key goes to the terminal at once",
                    InputMode.COMPOSING to "Words: suggestions, swiping, Chinese and Japanese",
                    InputMode.COMPOSER to "Composer: a text field, sent as a whole",
                ),
            ) { v -> onChange { it.copy(inputMode = v) } }
            Line()
            Item("Key bar", "Keys, rows, programs", R.drawable.ic_keyboard, onClick = { onGo(Screen.KeyBar) })
            Line()
            Range("Height of the keys", s.keyHeight, 34f..64f, 2f, { trim(it) }) { v -> onChange { it.copy(keyHeight = v) } }
            Range("Repeat a held key every", s.keyRepeatMs.toFloat(), 20f..200f, 10f, { "${it.roundToInt()} ms" }) { v -> onChange { it.copy(keyRepeatMs = v.roundToInt().toUInt()) } }
            SwitchItem("Vibrate on keys", on = s.haptics) { v -> onChange { it.copy(haptics = v) } }
            SwitchItem("Hide the key bar with a real keyboard", on = s.hideBarWithKeyboard) { v -> onChange { it.copy(hideBarWithKeyboard = v) } }
            Line()
            SwitchItem("Composer sends Enter too", on = s.composerEnter) { v -> onChange { it.copy(composerEnter = v) } }
            SwitchItem("Composer for coding agents", "Opens by itself when one is in front", s.composerForAgents) { v -> onChange { it.copy(composerForAgents = v) } }
            Item("Forget what the composer sent", null, onClick = onForget)
            Line()
            Pick(
                "Ctrl+Backspace", s.ctrlBackspace,
                listOf(CtrlBackspaceSends.ESC_BACKSPACE to "Esc, Backspace", CtrlBackspaceSends.CTRL_W to "Ctrl+W", CtrlBackspaceSends.CTRL_H to "Ctrl+H"),
            ) { v -> onChange { it.copy(ctrlBackspace = v) } }
            SwitchItem("Ctrl+Delete sends Alt+D", on = s.ctrlDeleteAltD) { v -> onChange { it.copy(ctrlDeleteAltD = v) } }
            Pick(
                "Show typed text before the computer answers", s.prediction,
                listOf(Prediction.AUTO to "On slow connections", Prediction.ALWAYS to "Always", Prediction.NEVER to "Never"),
            ) { v -> onChange { it.copy(prediction = v) } }
        }
        SectionTitle("Touch")
        Card {
            Pick("Tap on a link", s.linkTap, listOf(LinkTap.ASK to "Show where it goes", LinkTap.OPEN to "Open web pages at once", LinkTap.OFF to "Nothing")) { v -> onChange { it.copy(linkTap = v) } }
            Pick(
                "Two-finger tap and right click", s.menuClick,
                listOf(MenuClick.MENU to "Terminal menu", MenuClick.ALWAYS to "Terminal menu, in every program", MenuClick.PASTE to "Copy or paste", MenuClick.OFF to "Nothing"),
            ) { v -> onChange { it.copy(menuClick = v) } }
            SwitchItem("Pinch for the text size", on = s.pinchZoom) { v -> onChange { it.copy(pinchZoom = v) } }
            SwitchItem("Swipe between sessions", on = s.swipeSessions) { v -> onChange { it.copy(swipeSessions = v) } }
            SwitchItem("Volume keys change the text size", on = s.volumeKeysResize) { v -> onChange { it.copy(volumeKeysResize = v) } }
            SwitchItem("Keep the screen on", "While a terminal is open", s.keepScreenOn) { v -> onChange { it.copy(keepScreenOn = v) } }
        }
        SectionTitle("Copy and paste")
        Card {
            Pick(
                "Ask before pasting", s.confirmPaste,
                listOf(ConfirmPaste.SUSPICIOUS to "Commands and hidden characters", ConfirmPaste.MULTILINE to "Those and several lines", ConfirmPaste.NEVER to "Never"),
            ) { v -> onChange { it.copy(confirmPaste = v) } }
            SwitchItem("Copy when selecting", on = s.autoCopy) { v -> onChange { it.copy(autoCopy = v) } }
            SwitchItem("Unselect after copying", on = s.clearAfterCopy) { v -> onChange { it.copy(clearAfterCopy = v) } }
            Pick(
                "Programs may copy", s.programClipboard,
                listOf(ProgramClipboard.NOTIFY to "Yes, and tell me", ProgramClipboard.QUIET to "Yes", ProgramClipboard.DENY to "No"),
            ) { v -> onChange { it.copy(programClipboard = v) } }
        }
        SectionTitle("Mouse and trackpad")
        Card {
            Range("Lines per wheel step", s.scrollLines.toFloat(), 1f..20f, 1f, { trim(it) }) { v -> onChange { it.copy(scrollLines = v.roundToInt().toUInt()) } }
            Range("Trackpad speed", s.touchpadSpeed.toFloat(), 25f..400f, 25f, { "${it.roundToInt()} %" }) { v -> onChange { it.copy(touchpadSpeed = v.roundToInt().toUInt()) } }
            SwitchItem("Middle click pastes", on = s.middleClickPastes) { v -> onChange { it.copy(middleClickPastes = v) } }
            Pick("Links open on", s.linkMouse, listOf(LinkMouse.CTRL_CLICK to "Ctrl+click", LinkMouse.CLICK to "Click", LinkMouse.OFF to "Nothing")) { v -> onChange { it.copy(linkMouse = v) } }
        }
        SectionTitle("More")
        Card {
            Item("SSH keys", null, R.drawable.ic_key_round, onClick = { onGo(Screen.Keys) })
            Line()
            SwitchItem("Show drawing times", "Over the terminal, for reporting problems", s.showStats) { v -> onChange { it.copy(showStats = v) } }
            Line()
            Item("About goatty", BuildConfig.VERSION_NAME, R.drawable.ic_info, onClick = { onGo(Screen.About) })
        }
    }
}

private fun trim(v: Float) = "%.1f".format(v).removeSuffix(".0").removeSuffix(",0")

@Composable
private fun Range(title: String, value: Float, range: ClosedFloatingPointRange<Float>, step: Float, show: (Float) -> String, onChange: (Float) -> Unit) {
    var at by remember(value) { mutableFloatStateOf(value) }
    Column(Modifier.fillMaxWidth().padding(16.dp, 8.dp, 16.dp, 2.dp)) {
        Row {
            Text(title, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
            Text(show(at), color = goatty.muted.c, style = MaterialTheme.typography.bodyLarge)
        }
        Slider(
            at.coerceIn(range), { at = ((it - range.start) / step).roundToInt() * step + range.start }, Modifier.semantics { contentDescription = title },
            valueRange = range, onValueChangeFinished = { onChange(at) },
        )
    }
}

@Composable
private fun <T> Pick(title: String, value: T, choices: List<Pair<T, String>>, onPick: (T) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Item(title, choices.find { it.first == value }?.second, onClick = { open = true })
    if (open) {
        Ask(title, "Done", { open = false }, { open = false }) {
            Column {
                for ((v, label) in choices) ChoiceItem(label.substringBefore(": "), label.substringAfter(": ", "").ifEmpty { null }, v == value) {
                    onPick(v)
                    open = false
                }
            }
        }
    }
}

// ---- themes ----

@Composable
fun ThemesScreen(state: AppState) {
    val settings by state.core.settings.collectAsStateWithLifecycle()
    val themes by produceState(emptyList<ThemeChoice>()) { value = withContext(Dispatchers.Default) { state.core.app.themes() } }
    ThemesPage(settings, themes, { state.back() }) { f -> state.run({ state.core.change(f) }) }
}

@Composable
fun ThemesPage(s: Settings, themes: List<ThemeChoice>, onBack: () -> Unit = {}, onChange: ((Settings) -> Settings) -> Unit = {}) {
    // With "follow the phone" there are two to choose.
    var slot by remember { mutableIntStateOf(if (s.followSystem) 1 else 0) }
    Page("Theme", onBack) {
        Card {
            SwitchItem("Follow the phone's dark mode", on = s.followSystem) { on ->
                slot = if (on) 1 else 0
                onChange { it.copy(followSystem = on) }
            }
            if (s.followSystem) {
                Line()
                val name = { id: String -> themes.find { it.id == id }?.name ?: id }
                ChoiceItem("In the dark", name(s.themeDark), slot == 1) { slot = 1 }
                ChoiceItem("In daylight", name(s.themeLight), slot == 2) { slot = 2 }
            }
        }
        val chosen = when {
            !s.followSystem -> s.theme
            slot == 2 -> s.themeLight
            else -> s.themeDark
        }
        val pick = { t: ThemeChoice ->
            onChange {
                when {
                    !s.followSystem -> it.copy(theme = t.id)
                    slot == 2 -> it.copy(themeLight = t.id)
                    else -> it.copy(themeDark = t.id)
                }
            }
        }
        val (dark, light) = themes.partition { it.dark }
        for ((title, some) in if (slot == 2) listOf("Light" to light, "Dark" to dark) else listOf("Dark" to dark, "Light" to light)) {
            if (some.isEmpty()) continue
            SectionTitle(title)
            for (row in some.chunked(2)) {
                Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    for (t in row) Swatch(t, t.id == chosen, Modifier.weight(1f)) { pick(t) }
                    if (row.size == 1) Spacer(Modifier.weight(1f))
                }
            }
        }
    }
}

@Composable
private fun Swatch(t: ThemeChoice, on: Boolean, modifier: Modifier, onClick: () -> Unit) {
    val shape = MaterialTheme.shapes.medium
    Column(
        modifier.clip(shape).background(t.background.c).border(if (on) 2.dp else 1.dp, if (on) goatty.accent.c else goatty.border.c, shape)
            .clickable(onClickLabel = "Use this theme", onClick = onClick).padding(12.dp),
        Arrangement.spacedBy(8.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(t.name, Modifier.weight(1f), t.foreground.c, maxLines = 1, style = MaterialTheme.typography.labelLarge)
            if (on) Glyph(R.drawable.ic_check, "Chosen", 16.dp, t.accent.c)
        }
        Text("~/code $ make", color = t.foreground.c, fontFamily = FontFamily.Monospace, fontSize = 11.sp, maxLines = 1)
        Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            for (i in 1..6) Box(Modifier.weight(1f).height(10.dp).background((t.ansi.getOrNull(i) ?: t.foreground).c, MaterialTheme.shapes.extraSmall))
        }
    }
}

// ---- fonts ----

@Composable
fun FontsScreen(state: AppState) {
    val settings by state.core.settings.collectAsStateWithLifecycle()
    val context = LocalContext.current
    var version by remember { mutableIntStateOf(0) }
    val fonts = remember(version) { FontFiles.all(context) }
    val change = { f: (Settings) -> Settings -> state.run({ state.core.change(f) }) }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { files ->
        for (uri in files) {
            state.run({ FontFiles.import(context, uri) }, done = {
                version++
                if (it.monospaced) {
                    change { s -> s.copy(font = it.name) }
                } else {
                    state.say("“${FontFiles.label(it.name)}” isn't a monospaced font. Use it as a fallback for signs your font lacks.")
                }
            })
        }
    }
    Page("Font", { state.back() }, bottom = { PrimaryButton("Import a font", Modifier.fillMaxWidth()) { pick.launch(arrayOf("*/*")) } }) {
        val shown = remember(settings.font, settings.fontFallbacks, version) { FontFamily(FontFiles.set(context, settings.font, settings.fontFallbacks).face(0)) }
        Surface(Modifier.fillMaxWidth(), MaterialTheme.shapes.medium, goatty.terminal[17].c, goatty.terminal[16].c) {
            Text(
                "~/code \ue0a0 main \uf00c\n0O 1lI| {}[]() => != ->\nThe quick brown fox äöü ß\n┌─┬─┐ 日本語 😀", Modifier.padding(16.dp),
                fontFamily = shown, fontSize = settings.fontSize.coerceAtLeast(12f).sp, lineHeight = (settings.fontSize.coerceAtLeast(12f) * 1.4f).sp,
            )
        }
        Body("Nerd Font icons work with every font: goatty brings its own.", goatty.muted.c)
        Card {
            FontRow("JetBrains Mono", "Comes with goatty", settings.font == null, { change { it.copy(font = null) } }, null)
            for (f in fonts) {
                Line()
                FontRow(
                    FontFiles.label(f), f, settings.font == f, { change { it.copy(font = f, fontFallbacks = it.fontFallbacks - f) } },
                    onDelete = {
                        change { it.copy(font = it.font.takeIf { n -> n != f }, fontFallbacks = it.fontFallbacks - f) }
                        state.run({ FontFiles.delete(context, f) }, { version++ })
                    },
                )
            }
        }
        if (fonts.any { it != settings.font }) {
            SectionTitle("Look here for missing signs")
            Card {
                for (f in fonts.filter { it != settings.font }) {
                    SwitchItem(FontFiles.label(f), on = f in settings.fontFallbacks) { on ->
                        change { it.copy(fontFallbacks = if (on) it.fontFallbacks + f else it.fontFallbacks - f) }
                    }
                }
            }
        }
    }
}

@Composable
private fun FontRow(name: String, detail: String, on: Boolean, onPick: () -> Unit, onDelete: (() -> Unit)?) {
    Item(name, detail, detailLines = 1, onClick = onPick, trailing = {
        if (on) Glyph(R.drawable.ic_check, "Chosen", tint = goatty.accent.c)
        if (onDelete != null) IconAction(R.drawable.ic_trash, "Delete $name", onClick = onDelete)
    })
}

// ---- about ----

@Composable
fun AboutScreen(state: AppState) {
    val context = LocalContext.current
    var licence by remember { mutableStateOf<String?>(null) }
    val files = remember { context.assets.list("licenses").orEmpty().sorted() }
    val open = licence
    if (open != null) {
        val text by produceState<List<String>>(emptyList(), open) {
            value = withContext(Dispatchers.IO) { context.assets.open("licenses/$open").bufferedReader().use { it.readText().split("\n\n") } }
        }
        androidx.activity.compose.BackHandler { licence = null }
        Page(title(open), { licence = null }, scroll = false) {
            androidx.compose.foundation.lazy.LazyColumn(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                items(text.size) { Text(text[it], style = MaterialTheme.typography.bodySmall) }
            }
        }
        return
    }
    Page("About", { state.back() }) {
        Column(Modifier.fillMaxWidth().padding(vertical = 16.dp), Arrangement.spacedBy(10.dp), Alignment.CenterHorizontally) {
            androidx.compose.foundation.Image(androidx.compose.ui.res.painterResource(R.drawable.goatty), null, Modifier.size(80.dp))
            Text("goatty", style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.SemiBold)
            Body("Version ${BuildConfig.VERSION_NAME}", goatty.muted.c)
        }
        Card {
            Item("Source code", "github.com/goatty-dev", R.drawable.ic_code, onClick = {
                runCatching { context.startActivity(android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse("https://github.com/goatty-dev"))) }
                    .onFailure { state.say(it.words()) }
            })
        }
        SectionTitle("Licences")
        Card {
            files.forEachIndexed { i, f ->
                if (i > 0) Line()
                Item(title(f), null, R.drawable.ic_file_text, onClick = { licence = f })
            }
        }
    }
}

private fun title(file: String) = file.substringBeforeLast('.').substringBefore("-OFL").replace('-', ' ')
