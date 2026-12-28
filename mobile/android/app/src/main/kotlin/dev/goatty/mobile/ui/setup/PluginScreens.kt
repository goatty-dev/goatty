package dev.goatty.mobile.ui.setup

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.PluginCard
import dev.goatty.mobile.core.PluginControl
import dev.goatty.mobile.core.PluginOffer
import dev.goatty.mobile.core.PluginPlan
import dev.goatty.mobile.core.PluginProgress
import dev.goatty.mobile.core.PluginSetting
import dev.goatty.mobile.core.Reach
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.core.search
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Asking
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.ChoiceRow
import dev.goatty.mobile.ui.Code
import dev.goatty.mobile.ui.Empty
import dev.goatty.mobile.ui.FilterField
import dev.goatty.mobile.ui.Flip
import dev.goatty.mobile.ui.Glyph
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.IconTile
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Leads
import dev.goatty.mobile.ui.Aimed
import dev.goatty.mobile.ui.LocalAim
import dev.goatty.mobile.ui.Menu
import dev.goatty.mobile.ui.MenuItem
import dev.goatty.mobile.ui.Needs
import dev.goatty.mobile.ui.Notice
import dev.goatty.mobile.ui.Option
import dev.goatty.mobile.ui.Pill
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.Secret
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.Segments
import dev.goatty.mobile.ui.SwitchItem
import dev.goatty.mobile.ui.below
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.size
import dev.goatty.mobile.ui.hosts.More
import dev.goatty.mobile.ui.settings.AmountRow
import dev.goatty.mobile.ui.settings.Setting
import dev.goatty.mobile.ui.settings.TextDialog
import dev.goatty.mobile.ui.settings.TextsRow
import dev.goatty.mobile.ui.words
import kotlin.math.roundToInt
import kotlin.math.roundToLong
import kotlinx.coroutines.delay

@Composable
fun PluginsScreen(state: AppState) {
    var gallery by rememberSaveable { mutableStateOf(false) }
    HostPage(state, "Plugins", scroll = false, about = listOf("plugins."), top = { Segments(listOf(false to "Installed", true to "Get more"), gallery, icons = listOf(R.drawable.ic_puzzle, R.drawable.ic_download)) { gallery = it } }) { s ->
        if (!gallery) {
            // What a host lacks is its own business, also where all have the same setup.
            val setups by state.core.setups.collectAsStateWithLifecycle()
            val sync by state.core.sync.collectAsStateWithLifecycle()
            val others = if (s.reach is Reach.All) sync.hosts.filter { it.follows && it.connected && it.hostId != s.hostId }.mapNotNull { it.hostId } else emptyList()
            LaunchedEffect(others) { for (h in others) state.edit { state.core.app.loadSetup(h) } }
            val lacking = (listOf(s) + others.mapNotNull(setups::get)).filter { h -> state.fitting?.host == h.hostId || h.plugins.any { it.unfitted && it.enabled } }
            InstalledPlugins(s.plugins, {
                if (lacking.isNotEmpty()) Column(Modifier.padding(bottom = 14.dp), Arrangement.spacedBy(12.dp)) { for (h in lacking) ToolsNotice(state, h) }
            }, onSwitch = { p, on -> state.edit { state.core.app.setPluginOn(s.hostId, p.id, on) } }, onMore = { gallery = true }) { state.go(Screen.Plugin(it.id)) }
            return@HostPage
        }
        var offers by remember(s.hostId) { mutableStateOf<Result<List<PluginOffer>>?>(null) }
        var round by remember { mutableIntStateOf(0) }
        LaunchedEffect(s.hostId, s.plugins.size, round) {
            state.run({ state.core.app.pluginOffers(s.hostId, round > 0) }, { offers = Result.success(it) }, { offers = Result.failure(it) })
        }
        Gallery(offers, onAgain = {
            offers = null
            round++
        }) { state.go(if (it.installed) Screen.Plugin(it.id) else Screen.InstallPlugin(it.id)) }
    }
}

@Composable
fun ColumnScope.InstalledPlugins(all: List<PluginCard>, head: @Composable () -> Unit = {}, onSwitch: (PluginCard, Boolean) -> Unit = { _, _ -> }, onMore: () -> Unit = {}, onOpen: (PluginCard) -> Unit = {}) {
    LazyColumn(Modifier.weight(1f), contentPadding = below(80.dp)) {
        item("head") { head() }
        // Something to do comes first, then what one chose, then what was there anyway.
        val (update, rest) = all.partition { it.update != null }
        for ((title, some) in listOf("Updates" to update, "Added by you" to rest.filter { !it.builtin }, "Comes with goatty" to rest.filter { it.builtin })) {
            if (some.isEmpty()) continue
            item(title) { SectionTitle(title, Modifier.padding(bottom = 10.dp)) }
            group(some, { it.id }) { p ->
                val note = p.incompatible ?: "Not installed yet".takeIf { p.unfitted } ?: p.missing.ifEmpty { null }?.let { "Needs ${it.joinToString()}" }
                Item(
                    p.name, note ?: p.summary, leading = { IconTile(R.drawable.ic_puzzle, if (p.enabled) goatty.accentText.c else goatty.faint.c, back = if (p.enabled) goatty.accentSoft.c else goatty.control.c) },
                    titleColor = if (p.enabled) goatty.text.c else goatty.muted.c, onClick = { onOpen(p) },
                    trailing = {
                        if (p.update != null) Pill("Update", goatty.accentTone)
                        Flip(p.enabled, { onSwitch(p, it) }, Modifier.semantics { contentDescription = p.name })
                    },
                )
            }
        }
        item("more") { Column(Modifier.padding(top = 14.dp)) { Group { Item("Get more plugins", "For Git, Docker, files and more", R.drawable.ic_download, onClick = onMore, trailing = { Leads() }) } } }
    }
}

@Composable
fun ColumnScope.Gallery(offers: Result<List<PluginOffer>>?, onAgain: () -> Unit = {}, onOpen: (PluginOffer) -> Unit = {}) {
    val all = offers?.getOrNull()
    if (offers == null) return Waiting("Asking the registry")
    if (all == null) return Empty(R.drawable.ic_circle_x, "Couldn't get the list", offers.exceptionOrNull()?.words()) { QuietButton("Try again", R.drawable.ic_refresh, onClick = onAgain) }
    var query by rememberSaveable { mutableStateOf("") }
    FilterField(query, { query = it }, "Search plugins")
    val shown = remember(all, query) {
        if (query.isBlank()) all else search(query.trim(), all.map { (listOf(it.name, it.summary, it.group) + it.words).joinToString("\n") }).map { all[it.index.toInt()] }
    }
    LazyColumn(Modifier.weight(1f), contentPadding = below(80.dp)) {
        if (shown.isEmpty()) item { Empty(R.drawable.ic_search, "Nothing found") }
        for ((title, some) in if (query.isBlank()) shown.groupBy { it.group } else mapOf("" to shown)) {
            if (title.isNotEmpty()) item("title $title") { SectionTitle(title, Modifier.padding(bottom = 10.dp)) }
            group(some, { it.id }) { p ->
                Item(p.name, p.incompatible ?: p.summary, leading = { IconTile(R.drawable.ic_puzzle, if (p.incompatible == null) goatty.text.c else goatty.faint.c) }, onClick = { onOpen(p) }, trailing = {
                    if (p.installed) Pill("Installed", goatty.successTone) else Leads()
                })
            }
        }
    }
}

// ---- one plugin ----

class PluginActions(
    val switch: (Boolean) -> Unit = {},
    val set: (PluginSetting, List<String>?) -> Unit = { _, _ -> },
    val secret: (PluginSetting, String?) -> Unit = { _, _ -> },
    val update: () -> Unit = {},
    val go: (Screen) -> Unit = {},
)

@Composable
fun PluginScreen(state: AppState, id: String) {
    val app = state.core.app
    val context = LocalContext.current
    var menu by remember { mutableStateOf(false) }
    var removing by remember { mutableStateOf(false) }
    val (_, setup) = rememberSetup(state)
    val name = setup?.plugins?.find { it.id == id }?.name ?: "Plugin"
    HostPage(state, name, inner = true, actions = { s ->
        val p = s.plugins.find { it.id == id } ?: return@HostPage
        Box {
            IconAction(R.drawable.ic_ellipsis, "More", goatty.text.c) { menu = true }
            Menu(menu, { menu = false }) {
                p.homepage?.let { page ->
                    MenuItem("Its website", R.drawable.ic_external_link) {
                        menu = false
                        runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(page))) }
                    }
                }
                MenuItem("Reset its settings", R.drawable.ic_rotate_ccw, enabled = p.settings.any { it.changed }) {
                    menu = false
                    state.edit { app.resetPlugin(s.hostId, id) }
                }
                if (!p.builtin) MenuItem("Remove", R.drawable.ic_trash, danger = true) {
                    menu = false
                    removing = true
                }
            }
        }
        if (removing) Ask("Remove ${p.name}?", "Remove", {
            removing = false
            state.run({
                app.uninstallPlugin(s.hostId, id)
                state.core.reread(Topic.SETUP)
            }, {
                state.back()
                state.say("Removed ${p.name}")
            })
        }, { removing = false }, danger = true) { Body((if (s.reach is Reach.All) "All synced hosts lose it, with what it brought. " else "What it brought goes with it. ") + "Its settings are kept in case it comes back.") }
    }) { s ->
        val p = s.plugins.find { it.id == id }
        if (p == null) return@HostPage Empty(R.drawable.ic_puzzle, "Not on this host")
        PluginPage(p, PluginActions(
            switch = { on -> state.edit { app.setPluginOn(s.hostId, id, on) } },
            set = { x, v -> state.edit { app.setPluginSetting(s.hostId, id, x.id, v) } },
            secret = { x, v ->
                state.run({
                    app.setPluginSecret(s.hostId, id, x.id, v)
                    state.core.reread(Topic.SETUP)
                }, { state.say(if (v == null) "Forgotten" else "Kept on the host") })
            },
            update = { state.go(Screen.InstallPlugin(id)) }, go = state::go,
        )) { ToolsNotice(state, s.copy(plugins = listOf(p))) }
    }
}

/** Its first lines, and the rest for whoever wants to know. */
@Composable
private fun LongText(text: String) {
    var all by rememberSaveable(text) { mutableStateOf(false) }
    var more by remember(text) { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth().padding(horizontal = 4.dp)) {
        Text(
            text, color = goatty.muted.c, style = MaterialTheme.typography.bodyMedium, maxLines = if (all) Int.MAX_VALUE else 3, overflow = TextOverflow.Ellipsis,
            onTextLayout = { if (!all) more = it.hasVisualOverflow },
        )
        if (more) TextButton({ all = !all }, Modifier.offset(x = (-12).dp)) { Text(if (all) "Show less" else "Show more") }
    }
}

@Composable
fun PluginPage(p: PluginCard, does: PluginActions = PluginActions(), tools: @Composable () -> Unit = {}) {
    val aim = LocalAim.current.at
    var all by rememberSaveable { mutableStateOf(p.settings.any { it.advanced && it.label == aim }) }
    if (p.update != null) Notice(goatty.accentTone, "Version ${p.update} is there", null, R.drawable.ic_download) { QuietButton("Look at the update", R.drawable.ic_download, onClick = does.update) }
    if (p.incompatible != null) Notice(goatty.warningTone, "Doesn't work here", p.incompatible, R.drawable.ic_triangle_alert)
    if (p.unfitted) tools()
    else if (p.missing.isNotEmpty()) Notice(goatty.warningTone, "Needs ${p.missing.joinToString()}", "Install it on the host, and this plugin works.", R.drawable.ic_triangle_alert)
    LongText(p.description.trim().ifEmpty { p.summary })
    Group { SwitchItem(if (p.enabled) "On" else "Off", null, p.enabled, onChange = does.switch) }
    if (!p.enabled) return
    val places = listOf("alias" to Screen.Aliases, "snippet" to Screen.Snippets, "expansion" to Screen.Expansions, "command" to Screen.Commands)
    val (plain, more) = p.settings.partition { !it.advanced }
    for ((title, some) in plain.groupBy { it.group }) {
        SectionTitle(title ?: "Settings")
        Group { for (x in some) Aimed(x.label) { PluginRow(x, does) } }
    }
    if (more.isNotEmpty()) {
        Group { Item(if (all) "Fewer settings" else "More settings", icon = R.drawable.ic_sliders, onClick = { all = !all }, trailing = { Glyph(if (all) R.drawable.ic_chevron_up else R.drawable.ic_chevron_down, null, 18.dp, goatty.faint.c) }) }
        if (all) Group { for (x in more) Aimed(x.label) { PluginRow(x, does) } }
    }
    if (p.brings.isNotEmpty()) {
        SectionTitle("What it brings")
        Group {
            for (b in p.brings) {
                val to = places.find { it.first in b }?.second
                Item(b, onClick = to?.let { { does.go(it) } }, trailing = if (to != null) ({ Leads() }) else null)
            }
        }
    }
    Body(listOfNotNull("Version ${p.version}", if (p.personal) "your own" else "by ${p.publisher}").joinToString(", "), goatty.faint.c)
}

/** A setting of a plugin, as the plugin describes it. */
@Composable
private fun PluginRow(x: PluginSetting, does: PluginActions) {
    var asking by remember { mutableStateOf(false) }
    val set = { v: String -> does.set(x, listOf(v)) }
    val help = x.help.ifBlank { null }
    when (val c = x.control) {
        is PluginControl.Switch -> SwitchItem(x.label, help, c.on) { set(it.toString()) }
        is PluginControl.Choice -> ChoiceRow(x.label, c.options.map { Option(it.value, it.label) }, c.value, onPick = set)
        is PluginControl.Number -> {
            val (min, max) = c.min to c.max
            val shown = { n: Long -> listOf(n.toString(), c.unit).filter { it.isNotEmpty() }.joinToString(" ") }
            val steps = if (min != null && max != null) (max - min) / c.step.coerceAtLeast(1) else Long.MAX_VALUE
            if (min != null && max != null && steps <= 200) {
                AmountRow(x.label, min.toFloat()..max.toFloat(), c.step.toFloat(), { shown(it.roundToLong()) }, c.value.toFloat()) { set(it.roundToLong().toString()) }
            } else {
                Item(x.label, shown(c.value), onClick = { asking = true })
                if (asking) TextDialog(x.label, c.value.toString(), "", help, problem = { t ->
                    val n = t.toLongOrNull()
                    if (n == null) "A whole number" else if (min != null && n < min) "At least $min" else if (max != null && n > max) "At most $max" else null
                }, onDismiss = { asking = false }) {
                    asking = false
                    set(it)
                }
            }
        }
        is PluginControl.Text -> {
            Item(x.label, c.value.ifBlank { null } ?: help, onClick = { asking = true }, trailing = { Glyph(R.drawable.ic_pencil, null, 16.dp, goatty.faint.c, Modifier.padding(end = 6.dp)) })
            if (asking) TextDialog(x.label, c.value, c.placeholder, help, onDismiss = { asking = false }) {
                asking = false
                set(it)
            }
        }
        is PluginControl.Several -> TextsRow(x.label, help, "Add", c.placeholder, c.items) { does.set(x, it) }
        is PluginControl.Secret -> {
            Item(x.label, if (c.set) "Kept on the host" else help ?: "Not set", R.drawable.ic_key_round, onClick = { asking = true })
            if (asking) {
                val text = remember { TextFieldState() }
                Ask(x.label, "Save", {
                    asking = false
                    does.secret(x, text.text.toString())
                }, { asking = false }, enabled = text.text.isNotEmpty(), dismiss = if (c.set) "Forget it" else "Cancel", onOther = if (c.set) ({
                    asking = false
                    does.secret(x, null)
                }) else null) {
                    help?.let { Body(it, goatty.muted.c) }
                    Secret(text, x.label, hint = "It stays on the host, for this plugin only.")
                }
            }
        }
    }
}

// ---- installing ----

@Composable
fun InstallPluginScreen(state: AppState, id: String) {
    val app = state.core.app
    var plan by remember { mutableStateOf<Result<PluginPlan>?>(null) }
    var busy by remember { mutableStateOf(false) }
    var progress by remember { mutableStateOf<PluginProgress?>(null) }
    HostPage(state, plan?.getOrNull()?.name ?: "Plugin", inner = true) { s ->
        LaunchedEffect(s.hostId, id) { state.run({ app.planPlugin(s.hostId, id) }, { plan = Result.success(it) }, { plan = Result.failure(it) }) }
        LaunchedEffect(busy) {
            while (busy) {
                delay(500)
                state.run({ app.pluginInstalls(s.hostId)[id] }, { if (busy) progress = it }, {})
            }
        }
        PlanPage(plan, busy, progress, s.reach is Reach.All, onCancel = { state.run({ app.cancelPlugin(s.hostId, id) }) }) { agreed ->
            busy = true
            state.run({
                app.installPlugin(s.hostId, agreed)
                state.core.reread(Topic.SETUP)
            }, {
                busy = false
                state.back()
                state.go(Screen.Plugin(id))
                state.say(if (agreed.replaces == null) "${agreed.name} is installed" else "${agreed.name} is up to date")
            }, {
                busy = false
                if (progress !is PluginProgress.Cancelled) state.say(it.words())
                progress = null
            })
        }
    }
}

@Composable
fun PlanPage(plan: Result<PluginPlan>?, busy: Boolean = false, progress: PluginProgress? = null, all: Boolean = false, onCancel: () -> Unit = {}, onAgree: (PluginPlan) -> Unit = {}) {
    val p = plan?.getOrNull()
    if (p == null) {
        if (plan == null) Waiting("Reading what it does") else Empty(R.drawable.ic_circle_x, "This can't be installed", plan.exceptionOrNull()?.words())
        return
    }
    Body(p.description.trim())
    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        if (p.verified) Pill("Reviewed", goatty.successTone, R.drawable.ic_shield_check) else Pill("Not reviewed", goatty.warningTone, R.drawable.ic_triangle_alert)
        Pill(p.version)
        p.license?.let { Pill(it) }
    }
    if (p.warnings.isNotEmpty()) Notice(goatty.warningTone, "Good to know", p.warnings.joinToString("\n"), R.drawable.ic_info)
    if (p.requires.isNotEmpty()) Notice(goatty.warningTone, "Needs ${p.requires.joinToString()}", "goatty doesn't install that.", R.drawable.ic_package)
    if (busy) {
        Working(progress)
        QuietButton("Cancel", R.drawable.ic_x, Modifier.fillMaxWidth(), onClick = onCancel)
    } else {
        PrimaryButton(if (p.replaces == null) "Install" else "Update", R.drawable.ic_download, Modifier.fillMaxWidth()) { onAgree(p) }
        if (all) Body("All synced hosts get it.", goatty.muted.c)
    }
    if (p.items.isNotEmpty()) {
        SectionTitle("What it does")
        Group {
            for (i in p.items) Expandable(i.title, i.meaning, if (i.serious) R.drawable.ic_triangle_alert else R.drawable.ic_check, i.serious, i.details.joinToString("\n"))
            if (p.download > 0uL) Item("Downloads ${size(p.download)}", null, R.drawable.ic_download)
            if (p.also.isNotEmpty()) Item("Brings other plugins", p.also.joinToString(), R.drawable.ic_puzzle)
        }
    }
    if (p.code.isNotEmpty()) {
        SectionTitle("Its code")
        Group { for (c in p.code) Expandable(c.name, null, R.drawable.ic_code, false, c.text) }
    }
}

@Composable
private fun Expandable(title: String, detail: String?, icon: Int, serious: Boolean, more: String) {
    var open by rememberSaveable(title) { mutableStateOf(false) }
    Item(
        title, detail, icon, if (serious) goatty.warning.c else goatty.muted.c, onClick = { open = !open }.takeIf { more.isNotBlank() }, detailLines = 3,
        trailing = if (more.isBlank()) null else ({ Glyph(if (open) R.drawable.ic_chevron_up else R.drawable.ic_chevron_down, null, 18.dp, goatty.faint.c) }),
    )
    if (open) Code(more)
}

@Composable
private fun Working(progress: PluginProgress?) {
    val (text, part) = when (progress) {
        is PluginProgress.Downloading -> "Downloading ${progress.program}" to if (progress.total > 0uL) progress.done.toFloat() / progress.total.toFloat() else null
        PluginProgress.Activating, PluginProgress.Done -> "Setting it up" to null
        else -> "Starting" to null
    }
    Column(Modifier.fillMaxWidth().padding(vertical = 8.dp), Arrangement.spacedBy(10.dp)) {
        Text(if (part != null) "$text, ${(part * 100).roundToInt()} %" else text, color = goatty.text.c, style = MaterialTheme.typography.bodyMedium)
        if (part != null) LinearProgressIndicator({ part }, Modifier.fillMaxWidth().height(6.dp)) else LinearProgressIndicator(Modifier.fillMaxWidth().height(6.dp))
    }
}
