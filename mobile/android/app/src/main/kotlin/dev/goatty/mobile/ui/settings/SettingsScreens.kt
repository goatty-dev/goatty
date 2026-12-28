package dev.goatty.mobile.ui.settings

import android.provider.Settings as Phone
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Slider
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberSliderState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.AppLock
import dev.goatty.mobile.core.HostSetup
import dev.goatty.mobile.core.Reach
import dev.goatty.mobile.core.NotifyRule
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.core.ThemeChoice
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.ChoiceRow
import dev.goatty.mobile.ui.Empty
import dev.goatty.mobile.ui.Entry
import dev.goatty.mobile.ui.Field
import dev.goatty.mobile.ui.FilterField
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.IconTile
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Leads
import dev.goatty.mobile.ui.Mono
import dev.goatty.mobile.ui.Notice
import dev.goatty.mobile.ui.Option
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.Segments
import dev.goatty.mobile.ui.SwitchItem
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.Aimed
import dev.goatty.mobile.ui.find
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hasScreenLock
import dev.goatty.mobile.ui.hosts.PlainText
import dev.goatty.mobile.ui.notificationsAllowed
import dev.goatty.mobile.ui.openNotificationSettings
import dev.goatty.mobile.ui.rememberNotificationQuestion
import dev.goatty.mobile.ui.setup.news
import dev.goatty.mobile.ui.terminal.Drafts
import dev.goatty.mobile.ui.tile
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

@Composable
fun SettingsScreen(state: AppState) {
    // From a terminal it's a page like any other, with a way back.
    val back = if (state.stack.first() == Screen.Settings) null else ({ state.back(); Unit })
    val setups by state.core.setups.collectAsStateWithLifecycle()
    // What the plugins have is found too.
    val setup = setups[state.setupHost]
    LaunchedEffect(state.setupHost) { state.setupHost?.let { host -> state.run({ state.core.app.loadSetup(host) }) } }
    val sync by state.core.sync.collectAsStateWithLifecycle()
    // "This host only" is for one visit. Later nobody remembers it was chosen.
    LaunchedEffect(Unit) { for (s in setups.values) if (s.reach == Reach.Here) state.edit { state.core.app.setOnlyHere(s.hostId, false) } }
    SettingsHub(back, remember(setup?.plugins) { settingEntries(state, setup) }, sync = sync.news()) { state.go(it) }
}

@Composable
fun SettingsHub(onBack: (() -> Unit)? = null, all: List<Entry> = emptyList(), start: String = "", sync: Pair<String, Boolean>? = null, onGo: (Screen) -> Unit = {}) {
    var query by rememberSaveable { mutableStateOf(start) }
    BackHandler(query.isNotEmpty()) { query = "" }
    Page("Settings", onBack, big = onBack == null, top = { FilterField(query, { query = it }, "Search settings") }) {
        if (query.isNotBlank()) {
            val found = remember(query, all) { find(query, all).take(40) }
            if (found.isEmpty()) Empty(R.drawable.ic_search, "Nothing found", "Try another word.")
            Group { for (e in found) Item(e.name, e.detail, leading = { IconTile(e.icon) }, onClick = e.go, trailing = { Leads() }) }
            return@Page
        }
        for (shelf in SHELVES) {
            SectionTitle(shelf.title)
            Group {
                for (p in shelf.places) {
                    val news = sync.takeIf { p.to == Screen.Sync }
                    Item(p.title, news?.first ?: p.summary, leading = { IconTile(p.icon, badge = if (news?.second == true) goatty.warning.c else null) }, onClick = { onGo(p.to) }, trailing = { Leads() })
                }
            }
        }
    }
}

/** Everything one can look for in the settings. [setup]: with what the host's plugins have. */
fun settingEntries(state: AppState, setup: HostSetup?): List<Entry> = buildList {
    fun <S> of(sections: List<Section<S>>, place: Place) {
        for (x in sections.flatMap { it.settings }) {
            // What leads somewhere else goes right there.
            val to = (x as? Link)?.to
            add(Entry("Settings", x.title, place.title, listOf(x.words), (x as? Link)?.icon ?: place.icon) { if (to != null) state.go(to) else state.aimAt(x.title, place.to) })
        }
    }
    for (p in SHELVES.flatMap { it.places }) add(Entry("Settings", p.title, p.summary, listOf(p.words), p.icon) { state.go(p.to) })
    for (p in SettingsPage.entries) of(p.sections, p.place)
    for (p in ShellPage.entries) of(p.sections(setup?.windows == true), p.place)
    if (setup?.config?.managed == true) state.core.app.prompt(setup.hostId)?.let { prompt ->
        for (r in listOf(prompt.engine) + prompt.sections.flatMap { it.rows }) if (r.label != "Prompt") add(Entry("Settings", r.label, "Prompt", listOf(r.detail, r.key.replace('_', ' ')), R.drawable.ic_sliders) { state.aimAt(r.label, Screen.Prompt) })
        if (prompt.modules.isNotEmpty()) add(Entry("Settings", "Parts and their order", "Prompt", listOf("modules segments sort left right side"), R.drawable.ic_sliders) { state.go(Screen.PromptParts) })
        for (m in prompt.modules) add(Entry("Settings", m.label, "Part of the prompt", listOf(m.id, m.group), R.drawable.ic_sliders) { state.aimAt(m.label, Screen.PromptParts) })
    }
    for (p in setup?.plugins.orEmpty()) {
        add(Entry("Plugin", p.name, p.summary, listOf(p.id, "plugin"), R.drawable.ic_puzzle) { state.go(Screen.Plugin(p.id)) })
        for (x in p.settings) add(Entry("Plugin", x.label, p.name, listOf(x.help), R.drawable.ic_puzzle) { state.aimAt(x.label, Screen.Plugin(p.id)) })
    }
}

@Composable
fun SettingsOfScreen(state: AppState, page: SettingsPage) {
    val settings by state.core.settings.collectAsStateWithLifecycle()
    val context = LocalContext.current
    val themes by produceState(emptyList<ThemeChoice>()) { value = withContext(Dispatchers.Default) { state.core.app.themes() } }
    var refused by remember { mutableStateOf(false) }
    val ask = rememberNotificationQuestion(refused = { refused = true })
    if (refused) Ask("Your phone keeps goatty silent", "Phone settings", {
        refused = false
        context.openNotificationSettings()
    }, { refused = false }, dismiss = "Not now") { Body("Notifications are off in its settings.") }
    SettingsList(
        page, settings, themes, { state.back() }, { state.go(it) }, { f ->
            val now = state.core.settings.value
            if (f(now).tells().any { it !in now.tells() }) ask()
            // Nobody could open it again.
            if (now.appLock == AppLock.OFF && f(now).appLock != AppLock.OFF && !context.hasScreenLock()) state.say("Set a screen lock for this phone first.") else state.run({ state.core.change(f) })
        },
        onDeed = {
            when (it) {
                Deed.FORGET_COMPOSER -> {
                    Drafts(context).forgetHistory()
                    state.say("History emptied")
                }
            }
        },
    )
}

/** What it may notify about. */
private fun Settings.tells() = listOfNotNull(
    "waiting".takeIf { notifyWaiting }, "done".takeIf { notifyDone }, "programs".takeIf { notifyPrograms }, "system".takeIf { notifySystem != NotifyRule.NEVER },
)

@Composable
fun SettingsList(
    page: SettingsPage,
    s: Settings,
    themes: List<ThemeChoice> = emptyList(),
    onBack: () -> Unit = {},
    onGo: (Screen) -> Unit = {},
    onChange: ((Settings) -> Settings) -> Unit = {},
    onDeed: (Deed) -> Unit = {},
) {
    // Where a slider is while it's still held, for the preview.
    var trying by remember(s) { mutableStateOf<Settings?>(null) }
    Page(page.title, onBack, top = if (page == SettingsPage.APPEARANCE) ({ Preview(trying ?: s) }) else null) {
        if (page == SettingsPage.NOTIFICATIONS) Silenced()
        val theme = if (s.followSystem) "Follows the phone" else themes.find { it.id == s.theme }?.name ?: s.theme
        Sections(page.sections, s, onGo, onChange, { trying = it }, onDeed) { if (it.to == Screen.Themes) theme else it.now(s) }
    }
}

/** Settings of any kind, drawn from their description. */
@Composable
fun <S> Sections(
    sections: List<Section<S>>,
    s: S,
    onGo: (Screen) -> Unit,
    onChange: ((S) -> S) -> Unit,
    onTry: (S) -> Unit = {},
    onDeed: (Deed) -> Unit = {},
    now: (Link<S>) -> String? = { it.now(s) },
) {
    for (section in sections) {
        section.title?.let { SectionTitle(it) }
        Group { for (x in section.settings) Aimed(x.title) { SettingRow(x, s, onGo, onChange, onTry, onDeed, now) } }
    }
}

/** The phone has the last word on notifications: nothing below comes through without it. */
@Composable
private fun Silenced() {
    val context = LocalContext.current
    // Looked up again on the way back from the phone's settings.
    val shown by LocalLifecycleOwner.current.lifecycle.currentStateFlow.collectAsStateWithLifecycle()
    if (remember(shown) { context.notificationsAllowed() }) return
    val ask = rememberNotificationQuestion(refused = context::openNotificationSettings)
    Notice(goatty.warningTone, "Your phone keeps goatty silent", "Until you allow it, nothing gets through.", R.drawable.ic_bell) { QuietButton("Allow", R.drawable.ic_bell, onClick = ask) }
}

@Composable
private fun <S> SettingRow(x: Setting<S>, s: S, onGo: (Screen) -> Unit, onChange: ((S) -> S) -> Unit, onTry: (S) -> Unit, onDeed: (Deed) -> Unit, now: (Link<S>) -> String?) = when (x) {
    is Toggle -> SwitchItem(x.title, x.detail, x.get(s)) { on -> onChange { x.set(it, on) } }
    is Pick<S, *> -> PickRow(x, s, onChange)
    is Amount -> AmountRow(x.title, x.range, x.step, x.show, x.get(s), { onTry(x.set(s, it)) }) { v -> onChange { x.set(it, v) } }
    is Words -> WordsRow(x, x.get(s)) { v -> onChange { x.set(it, v) } }
    is Texts -> TextsRow(x.title, x.detail, x.add, x.placeholder, x.get(s)) { v -> onChange { x.set(it, v) } }
    is Link -> Item(x.title, now(x), x.icon, onClick = { onGo(x.to) }, trailing = { Leads() })
    is Act -> Item(x.title, x.detail, x.icon, onClick = { onDeed(x.what) })
}

@Composable
private fun <S, T> PickRow(x: Pick<S, T>, s: S, onChange: ((S) -> S) -> Unit) {
    val now = x.get(s)
    val pick = { v: T -> onChange { x.set(it, v) } }
    if (x.inline) return InlinePick(x.title, x.choices, now, pick)
    val choices = if (x.choices.any { it.value == now }) x.choices else x.choices + Option(now, x.other(now))
    ChoiceRow(x.title, choices, now, onPick = pick)
}

/** Few short choices, all of them to see. */
@Composable
fun <T> InlinePick(title: String, choices: List<Option<T>>, now: T, onPick: (T) -> Unit) {
    Column(Modifier.fillMaxWidth().tile().padding(16.dp, 12.dp, 16.dp, 14.dp), Arrangement.spacedBy(12.dp)) {
        Text(title, color = goatty.text.c, style = MaterialTheme.typography.bodyLarge)
        Segments(choices.map { it.value to it.label }, now, onPick = onPick)
    }
}

/** One of a few, or something typed. */
@Composable
private fun <S> WordsRow(x: Words<S>, now: String?, onChange: (String?) -> Unit) {
    var asking by remember { mutableStateOf(false) }
    val known = x.choices.any { it.value == now }
    val choices = x.choices + (if (known) emptyList() else listOf(Option(now, now.orEmpty()))) + Option(OTHER, "Something else", x.ask)
    ChoiceRow(x.title, choices, now) { if (it == OTHER) asking = true else onChange(it) }
    if (asking) TextDialog(x.title, if (known) "" else now.orEmpty(), x.placeholder, x.ask, onDismiss = { asking = false }) {
        asking = false
        onChange(it.ifBlank { null })
    }
}

private const val OTHER = "\u0000"

/** Several texts below a title, each with a way to take it out. */
@Composable
fun TextsRow(title: String, detail: String?, add: String, placeholder: String, now: List<String>, problem: (String) -> String? = { null }, onChange: (List<String>) -> Unit) {
    var asking by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth().tile().padding(start = 16.dp, top = 12.dp, bottom = 6.dp, end = 6.dp)) {
        Text(title, color = goatty.text.c, style = MaterialTheme.typography.bodyLarge)
        if (!detail.isNullOrEmpty()) Text(detail, Modifier.padding(top = 3.dp, end = 10.dp), goatty.muted.c, style = MaterialTheme.typography.bodyMedium)
        for (t in now) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text(t, Modifier.weight(1f), goatty.text.c, style = MaterialTheme.typography.bodyMedium, fontFamily = Mono)
                IconAction(R.drawable.ic_x, "Remove $t") { onChange(now - t) }
            }
        }
        TextButton({ asking = true }, Modifier.offset(x = (-12).dp)) { Text(add) }
    }
    if (asking) TextDialog(add, "", placeholder, null, "Add", problem, { asking = false }) {
        asking = false
        if (it.isNotBlank() && it !in now) onChange(now + it)
    }
}

/** Asks for one line that isn't a name but something a computer reads. */
@Composable
fun TextDialog(
    title: String, start: String, placeholder: String, hint: String?, confirm: String = "Save", problem: (String) -> String? = { null }, onDismiss: () -> Unit, onText: (String) -> Unit,
) {
    var text by remember { mutableStateOf(start) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    val wrong = text.trim().ifEmpty { null }?.let(problem)
    val done = { if (wrong == null) onText(text.trim()) }
    Ask(title, confirm, done, onDismiss, enabled = wrong == null) {
        Field(text, { text = it }, title, Modifier.focusRequester(focus), placeholder, hint, wrong, PlainText, mono = true, onGo = done)
    }
}

/**
 * The name and the value on one line, the slider below it between the buttons
 * for single steps. It changes the setting when it's let go.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AmountRow(title: String, range: ClosedFloatingPointRange<Float>, step: Float, show: (Float) -> String, value: Float, onTry: (Float) -> Unit = {}, onChange: (Float) -> Unit) {
    var at by remember(value) { mutableFloatStateOf(value) }
    fun snap(v: Float) = (((v - range.start) / step).roundToInt() * step + range.start).coerceIn(range)
    fun go(by: Int) {
        val to = snap(at + by * step)
        if (to == at) return
        at = to
        onChange(to)
    }
    val slider = rememberSliderState(at, trackRange = range)
    SideEffect { if (slider.value != at) slider.value = at.coerceIn(range) }
    Column(Modifier.fillMaxWidth().tile().padding(top = 12.dp, bottom = 6.dp)) {
        Row(Modifier.padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(title, Modifier.weight(1f), goatty.text.c, style = MaterialTheme.typography.bodyLarge)
            Text(show(at), color = goatty.accentText.c, style = MaterialTheme.typography.titleMedium)
        }
        Row(Modifier.padding(horizontal = 4.dp), Arrangement.spacedBy(4.dp), Alignment.CenterVertically) {
            IconAction(R.drawable.ic_minus, "${title}: less", enabled = at > range.start) { go(-1) }
            Slider(
                slider,
                {
                    val to = snap(it)
                    if (to != at) {
                        at = to
                        onTry(to)
                    }
                },
                Modifier.weight(1f).semantics {
                    contentDescription = title
                    stateDescription = show(at)
                },
                onValueChangeFinished = { onChange(at) },
            )
            IconAction(R.drawable.ic_plus, "${title}: more", enabled = at < range.endInclusive) { go(1) }
        }
    }
}
