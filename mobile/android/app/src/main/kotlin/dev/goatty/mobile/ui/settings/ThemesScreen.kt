package dev.goatty.mobile.ui.settings

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.core.ThemeChoice
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.ChoiceItem
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Menu
import dev.goatty.mobile.ui.MenuItem
import dev.goatty.mobile.ui.Mono
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.SwitchItem
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.More
import dev.goatty.mobile.ui.setup.rememberOpenText
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

@Composable
fun ThemesScreen(state: AppState) {
    val settings by state.core.settings.collectAsStateWithLifecycle()
    var round by remember { mutableIntStateOf(0) }
    LaunchedEffect(state.top) { round++ }
    val themes by produceState(emptyList<ThemeChoice>(), round) { value = withContext(Dispatchers.Default) { state.core.app.themes() } }
    val open = rememberOpenText(state) { name, text ->
        state.run({ state.core.app.importThemes(text, name.substringBeforeLast('.')).also { state.core.reread(Topic.SETTINGS) } }, { ids ->
            round++
            state.say(if (ids.size == 1) "Added 1 theme" else "Added ${ids.size} themes")
        })
    }
    ThemesPage(settings, themes, { state.back() }, onEdit = { state.go(Screen.EditTheme(it)) }, onImport = open) { f -> state.run({ state.core.change(f) }) }
}

@Composable
fun ThemesPage(s: Settings, themes: List<ThemeChoice>, onBack: () -> Unit = {}, onEdit: (String) -> Unit = {}, onImport: () -> Unit = {}, onChange: ((Settings) -> Settings) -> Unit = {}) {
    // With "follow the phone" there are two to choose.
    var slot by remember { mutableIntStateOf(if (s.followSystem) 1 else 0) }
    val chosen = when {
        !s.followSystem -> s.theme
        slot == 2 -> s.themeLight
        else -> s.themeDark
    }
    var menu by remember { mutableStateOf(false) }
    Page("Theme", onBack, actions = {
        Box {
            IconAction(R.drawable.ic_ellipsis, "More", goatty.text.c) { menu = true }
            Menu(menu, { menu = false }) {
                fun then(what: () -> Unit) = {
                    menu = false
                    what()
                }
                MenuItem("Change its colors", R.drawable.ic_pencil, onClick = then { onEdit(chosen) })
                MenuItem("Add one from a file", R.drawable.ic_download, onClick = then(onImport))
            }
        }
    }) {
        Group {
            SwitchItem("Follow the phone", "Dark at night, light by day", on = s.followSystem) { on ->
                slot = if (on) 1 else 0
                onChange { it.copy(followSystem = on) }
            }
            if (s.followSystem) {
                val name = { id: String -> themes.find { it.id == id }?.name ?: id }
                ChoiceItem("Dark", name(s.themeDark), slot == 1) { slot = 1 }
                ChoiceItem("Light", name(s.themeLight), slot == 2) { slot = 2 }
            }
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
        val (own, goattys) = themes.partition { it.own }
        val (dark, light) = goattys.partition { it.dark }
        for ((title, some) in listOf("Yours" to own) + if (slot == 2) listOf("Light" to light, "Dark" to dark) else listOf("Dark" to dark, "Light" to light)) {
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
        Text("~/code $ make", color = t.foreground.c, fontFamily = Mono, fontSize = 11.sp, maxLines = 1)
        Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            for (i in 1..6) Box(Modifier.weight(1f).height(10.dp).background((t.ansi.getOrNull(i) ?: t.foreground).c, MaterialTheme.shapes.extraSmall))
        }
    }
}
