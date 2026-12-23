package dev.goatty.mobile.ui.settings

import android.provider.Settings as Phone
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Slider
import androidx.compose.material3.Text
import androidx.compose.material3.rememberSliderState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.AppLock
import dev.goatty.mobile.core.NotifyRule
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.core.ThemeChoice
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.ChoiceRow
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.IconTile
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Leads
import dev.goatty.mobile.ui.Notice
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.Segments
import dev.goatty.mobile.ui.SwitchItem
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hasScreenLock
import dev.goatty.mobile.ui.notificationsAllowed
import dev.goatty.mobile.ui.openNotificationSettings
import dev.goatty.mobile.ui.rememberNotificationQuestion
import dev.goatty.mobile.ui.terminal.Drafts
import dev.goatty.mobile.ui.tile
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

@Composable
fun SettingsScreen(state: AppState) {
    val settings by state.core.settings.collectAsStateWithLifecycle()
    // From a terminal it's a page like any other, with a way back.
    SettingsHub(settings, if (state.stack.first() == Screen.Settings) null else ({ state.back() })) { state.go(it) }
}

@Composable
fun SettingsHub(s: Settings, onBack: (() -> Unit)? = null, onGo: (Screen) -> Unit = {}) {
    Page("Settings", onBack, big = onBack == null) {
        for (shelf in SHELVES) {
            SectionTitle(shelf.title)
            Group {
                for (p in shelf.pages) Item(p.title, p.summary, leading = { IconTile(p.icon) }, onClick = { onGo(Screen.SettingsOf(p)) }, trailing = { Leads() })
                for (l in shelf.links) Item(l.title, l.now(s), leading = { IconTile(l.icon) }, onClick = { onGo(l.to) }, trailing = { Leads() })
            }
        }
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
        for (section in page.sections) {
            section.title?.let { SectionTitle(it) }
            Group { for (x in section.settings) Row(x, s, themes, onGo, onChange, { trying = it }, onDeed) }
        }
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
private fun Row(
    x: Setting,
    s: Settings,
    themes: List<ThemeChoice>,
    onGo: (Screen) -> Unit,
    onChange: ((Settings) -> Settings) -> Unit,
    onTry: (Settings) -> Unit,
    onDeed: (Deed) -> Unit,
) = when (x) {
    is Toggle -> SwitchItem(x.title, x.detail, x.get(s)) { on -> onChange { x.set(it, on) } }
    is Pick<*> -> PickRow(x, s, onChange)
    is Amount -> AmountRow(x, x.get(s), { onTry(x.set(s, it)) }) { v -> onChange { x.set(it, v) } }
    is Link -> Item(
        x.title,
        when {
            x.to != Screen.Themes -> x.now(s)
            s.followSystem -> "Follows the phone"
            else -> themes.find { it.id == s.theme }?.name ?: s.theme
        },
        x.icon, onClick = { onGo(x.to) }, trailing = { Leads() },
    )
    is Act -> Item(x.title, x.detail, x.icon, onClick = { onDeed(x.what) })
}

@Composable
private fun <T> PickRow(x: Pick<T>, s: Settings, onChange: ((Settings) -> Settings) -> Unit) {
    val now = x.get(s)
    val pick = { v: T -> onChange { x.set(it, v) } }
    if (x.inline) {
        Column(Modifier.fillMaxWidth().tile().padding(16.dp, 12.dp, 16.dp, 14.dp), Arrangement.spacedBy(12.dp)) {
            Text(x.title, color = goatty.text.c, style = MaterialTheme.typography.bodyLarge)
            Segments(x.choices.map { it.value to it.label }, now, onPick = pick)
        }
        return
    }
    ChoiceRow(x.title, x.choices, now, onPick = pick)
}

/**
 * The name and the value on one line, the slider below it between the buttons
 * for single steps. It changes the setting when it's let go.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun AmountRow(x: Amount, value: Float, onTry: (Float) -> Unit, onChange: (Float) -> Unit) {
    var at by remember(value) { mutableFloatStateOf(value) }
    fun snap(v: Float) = (((v - x.range.start) / x.step).roundToInt() * x.step + x.range.start).coerceIn(x.range)
    fun step(by: Int) {
        val to = snap(at + by * x.step)
        if (to == at) return
        at = to
        onChange(to)
    }
    val slider = rememberSliderState(at, trackRange = x.range)
    SideEffect { if (slider.value != at) slider.value = at.coerceIn(x.range) }
    Column(Modifier.fillMaxWidth().tile().padding(top = 12.dp, bottom = 6.dp)) {
        Row(Modifier.padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(x.title, Modifier.weight(1f), goatty.text.c, style = MaterialTheme.typography.bodyLarge)
            Text(x.show(at), color = goatty.accentText.c, style = MaterialTheme.typography.titleMedium)
        }
        Row(Modifier.padding(horizontal = 4.dp), Arrangement.spacedBy(4.dp), Alignment.CenterVertically) {
            IconAction(R.drawable.ic_minus, "${x.title}: less", enabled = at > x.range.start) { step(-1) }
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
                    contentDescription = x.title
                    stateDescription = x.show(at)
                },
                onValueChangeFinished = { onChange(at) },
            )
            IconAction(R.drawable.ic_plus, "${x.title}: more", enabled = at < x.range.endInclusive) { step(1) }
        }
    }
}
