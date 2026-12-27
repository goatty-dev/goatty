package dev.goatty.mobile.ui.setup

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Checkbox
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.AgentHook
import dev.goatty.mobile.core.FoundAlias
import dev.goatty.mobile.core.Generation
import dev.goatty.mobile.core.HostConfig
import dev.goatty.mobile.core.HostSetup
import dev.goatty.mobile.core.PartState
import dev.goatty.mobile.core.Reach
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.core.ShellPart
import dev.goatty.mobile.core.ShellReport
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.Empty
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Leads
import dev.goatty.mobile.ui.Notice
import dev.goatty.mobile.ui.Pill
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.SwitchItem
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.ago
import dev.goatty.mobile.ui.hosts.nameOf
import dev.goatty.mobile.ui.hosts.Check
import dev.goatty.mobile.ui.hosts.of
import dev.goatty.mobile.ui.settings.Sections
import dev.goatty.mobile.ui.settings.ShellPage
import dev.goatty.mobile.ui.settings.TextsRow
import dev.goatty.mobile.ui.settings.Toggle
import dev.goatty.mobile.ui.words

/** Change one of the values a host's shells are set up with. */
fun AppState.configure(host: String, change: (HostConfig) -> HostConfig) = edit { core.app.setHostConfig(host, change(core.app.setup(host).config)) }

@Composable
fun ShellScreen(state: AppState, page: ShellPage) = HostPage(state, page.title, about = page.about) { s ->
    val change = { f: (HostConfig) -> HostConfig -> state.configure(s.hostId, f) }
    val hosts by state.core.hosts.collectAsStateWithLifecycle()
    val sections = page.sections(s.windows, hosts.of(s.hostId)?.let { hosts.nameOf(it.host) }.takeIf { s.reach is Reach.All })
    if (!s.config.managed) {
        // Nothing else here does anything without it.
        val first = page.sections(s.windows).first().takeIf { page == ShellPage.SHELL }
        Sections(
            listOf(dev.goatty.mobile.ui.settings.Section(null, first?.settings ?: listOf<Toggle<HostConfig>>(ShellPage.managed(s.windows)))), s.config, state::go, change,
        )
        Body("Off: your own configuration runs unchanged.", goatty.muted.c)
        return@HostPage
    }
    Sections(sections, s.config, state::go, change)
    if (s.reach is Reach.All && page != ShellPage.HISTORY) Body("To set these for another host, pick it at the top.", goatty.muted.c)
    if (page == ShellPage.HISTORY) Finding(state, s)
}

/** The plugins that search the history, where people look for them. */
@Composable
private fun Finding(state: AppState, s: HostSetup) {
    val (fzf, tab) = listOf("fzf", "fzf-tab").map { id -> s.plugins.find { it.id == id } }
    if (fzf == null) return
    SectionTitle("Search")
    Group {
        SwitchItem("Fuzzy history search", "Ctrl+R searches as you type", fzf.enabled) { state.edit { state.core.app.setPluginOn(s.hostId, fzf.id, it) } }
        if (tab != null) SwitchItem("Fuzzy Tab completion", "Tab opens the matches as a list", tab.enabled && fzf.enabled, enabled = fzf.enabled) { state.edit { state.core.app.setPluginOn(s.hostId, tab.id, it) } }
    }
}

@Composable
fun FoldersScreen(state: AppState) = HostPage(state, "Your folders", inner = true, one = true) { s ->
    Group {
        TextsRow(
            "Folders for programs", "Programs in them work in every new shell.", "Add a folder", if (s.windows) "C:\\tools\\bin" else "~/bin", s.config.path,
            { state.core.app.pathProblem(s.hostId, it) },
        ) { all -> state.configure(s.hostId) { it.copy(path = all) } }
    }
}

// ---- aliases from the user's own files ----

@Composable
fun FoundAliasesScreen(state: AppState) = HostPage(state, "Copy your aliases", inner = true) { s ->
    var found by remember { mutableStateOf<Result<List<FoundAlias>>?>(null) }
    LaunchedEffect(s.hostId) { state.run({ state.core.app.foundAliases(s.hostId) }, { found = Result.success(it) }, { found = Result.failure(it) }) }
    FoundAliasesPage(found) { picked ->
        state.edit(done = {
            state.say(if (picked.size == 1) "Copied 1 alias" else "Copied ${picked.size} aliases")
            state.back()
        }) { state.core.app.takeOverAliases(s.hostId, picked) }
    }
}

@Composable
fun FoundAliasesPage(found: Result<List<FoundAlias>>?, onTake: (List<FoundAlias>) -> Unit = {}) {
    val all = found?.getOrNull()
    when {
        found == null -> Waiting("Reading your startup files")
        all == null -> Empty(R.drawable.ic_circle_x, "Couldn't read them", found.exceptionOrNull()?.words())
        all.isEmpty() -> Empty(R.drawable.ic_circle_check, "Nothing left to copy", "goatty has every alias your shell defines.")
        else -> {
            // What a framework defines comes in the hundreds, and nobody chose it.
            var picked by remember(all) { mutableStateOf(all.filter { it.own }.toSet()) }
            PrimaryButton(if (picked.isEmpty()) "Copy" else "Copy ${picked.size}", R.drawable.ic_copy, Modifier.fillMaxWidth(), picked.isNotEmpty()) { onTake(picked.toList()) }
            for ((title, some) in listOf("From your files" to all.filter { it.own }, "From what they load" to all.filter { !it.own })) {
                if (some.isEmpty()) continue
                SectionTitle(title)
                Group {
                    for (a in some) {
                        val on = a in picked
                        val flip = { picked = if (on) picked - a else picked + a }
                        Item(if (a.suffix) ".${a.name}" else a.name, a.command, onClick = flip, detailLines = 1, trailing = { Checkbox(on, { flip() }) })
                    }
                }
            }
        }
    }
}

@Composable
fun Waiting(what: String) {
    Row(Modifier.fillMaxWidth().padding(vertical = 48.dp), Arrangement.spacedBy(12.dp, Alignment.CenterHorizontally), Alignment.CenterVertically) {
        Spinner(18.dp)
        Text(what, color = goatty.muted.c, style = MaterialTheme.typography.bodyMedium)
    }
}

// ---- looking after it ----

@Composable
fun HealthScreen(state: AppState) = HostPage(state, "Shell check", one = true) { s ->
    var report by remember(s.hostId) { mutableStateOf<Result<ShellReport>?>(null) }
    var again by remember { mutableIntStateOf(0) }
    LaunchedEffect(s.hostId, again) {
        report = null
        state.run({ state.core.app.shellReport(s.hostId) }, { report = Result.success(it) }, { report = Result.failure(it) })
    }
    ToolsNotice(state, s)
    // Once everything is there, it looks again.
    LaunchedEffect(state.fitting == null) { if (state.fitting == null && report != null) again++ }
    HealthPage(report, onPlugin = { p -> p.plugin?.let { id -> state.go(if (s.plugins.any { it.id == id }) Screen.Plugin(id) else Screen.InstallPlugin(id)) } }, onAgain = { again++ }, onReload = { state.reloadShells(s.hostId) })
}

@Composable
fun HealthPage(report: Result<ShellReport>?, onPlugin: (ShellPart) -> Unit = {}, onAgain: () -> Unit = {}, onReload: () -> Unit = {}) {
    val r = report?.getOrNull()
    if (r == null) {
        if (report == null) Waiting("Starting a shell to look at it")
        else Empty(R.drawable.ic_circle_x, "The check didn't work", report.exceptionOrNull()?.words()) { QuietButton("Try again", R.drawable.ic_refresh, onClick = onAgain) }
        return
    }
    // What's missing has its own notice.
    val missing = r.parts.any { it.state == PartState.MISSING }
    if (r.problems.isEmpty() && !missing) {
        Notice(goatty.successTone, "Everything works", r.startsInMs?.let { "A new shell is ready in $it ms." }, R.drawable.ic_circle_check)
    } else {
        for (p in r.problems) Notice(goatty.warningTone, p, null, R.drawable.ic_triangle_alert)
        r.startsInMs?.let { Body("A new shell is ready in $it ms.", goatty.muted.c) }
    }
    Group {
        Item("Shell", r.shell, R.drawable.ic_shell, detailLines = 1)
        for (p in r.parts) {
            val (icon, tint) = when (p.state) {
                PartState.FINE -> R.drawable.ic_circle_check to goatty.success.c
                PartState.OPTIONAL -> R.drawable.ic_plus to goatty.faint.c
                PartState.OFF -> R.drawable.ic_minus to goatty.faint.c
                PartState.MISSING -> R.drawable.ic_triangle_alert to goatty.warning.c
            }
            val leads = p.plugin != null && p.state != PartState.FINE
            Item(p.name, p.detail.ifEmpty { null }, icon, tint, onClick = { onPlugin(p) }.takeIf { leads }, trailing = { if (leads) Leads() })
        }
    }
    // Below each other where the text is large.
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        QuietButton("Check again", R.drawable.ic_stethoscope, onClick = onAgain)
        QuietButton("Reload shells", R.drawable.ic_refresh, onClick = onReload)
    }
}

/** Which coding agents tell goatty what conversation they have in a tab. */
@Composable
fun AgentHooksScreen(state: AppState) = HostPage(state, "Agent hooks", inner = true, one = true) { s ->
    var all by remember(s.hostId) { mutableStateOf<Result<List<AgentHook>>?>(null) }
    val app = state.core.app
    LaunchedEffect(s.hostId) { state.run({ app.agentHooks(s.hostId) }, { all = Result.success(it) }, { all = Result.failure(it) }) }
    AgentHooksPage(all) { h, on -> state.run({ app.setAgentHook(s.hostId, h.agent, on) }, { all = Result.success(it) }) }
}

@Composable
fun AgentHooksPage(all: Result<List<AgentHook>>?, onSwitch: (AgentHook, Boolean) -> Unit = { _, _ -> }) {
    val list = all?.getOrNull()
    when {
        all == null -> Waiting("Looking for coding agents")
        list == null -> Empty(R.drawable.ic_circle_x, "That didn't work", all.exceptionOrNull()?.words())
        list.isEmpty() -> Empty(R.drawable.ic_bot, "No coding agent there", "Claude Code, Codex, Copilot CLI, Antigravity and OpenCode show up here once they're set up.")
        else -> {
            Body("An agent with a hook tells goatty which conversation it has in a tab. After a reboot exactly that one continues.", goatty.muted.c)
            Group { for (h in list) SwitchItem(h.name, h.problem ?: h.note ?: h.file, h.on, enabled = h.problem == null) { onSwitch(h, it) } }
            for (h in list.filter { it.outdated }) Notice(goatty.warningTone, "${h.name} uses an older goattyd", null, R.drawable.ic_triangle_alert) {
                QuietButton("Update its hook", R.drawable.ic_refresh) { onSwitch(h, true) }
            }
        }
    }
}

@Composable
fun VersionsScreen(state: AppState) = HostPage(state, "Earlier versions", one = true) { s ->
    var all by remember(s.hostId) { mutableStateOf<Result<List<Generation>>?>(null) }
    var asking by remember { mutableStateOf<Generation?>(null) }
    var round by remember { mutableIntStateOf(0) }
    LaunchedEffect(s.hostId, s.saving, round) { state.run({ state.core.app.generations(s.hostId) }, { all = Result.success(it) }, { all = Result.failure(it) }) }
    VersionsPage(all) { asking = it }
    asking?.let { g ->
        Ask("Go back to this version?", "Go back", {
            asking = null
            state.edit(done = {
                round++
                state.say("New shells use that version")
            }) { state.core.app.rollBack(s.hostId, g.number) }
        }, { asking = null }) { Body("Settings, plugins and aliases of the shell become what they were then: ${ago(g.created).lowercase()}. Nothing newer is lost: it stays in this list.")
            if (s.reach is Reach.All || s.reach == Reach.Here) Body("Only this host goes back. The others keep what they have.") }
    }
}

@Composable
fun VersionsPage(all: Result<List<Generation>>?, onPick: (Generation) -> Unit = {}) {
    val list = all?.getOrNull()
    when {
        all == null -> Waiting("Looking")
        list == null -> Empty(R.drawable.ic_circle_x, "Couldn't read them", all.exceptionOrNull()?.words())
        list.isEmpty() -> Empty(R.drawable.ic_history, "No versions yet", "Every change to the shell's settings leaves one.")
        else -> Group {
            for (g in list.sortedByDescending { it.number }) {
                Item(
                    g.name ?: g.changes.joinToString(", ").replaceFirstChar(Char::uppercase).ifEmpty { "Version ${g.number}" }, ago(g.created), onClick = { onPick(g) }.takeIf { !g.active },
                    trailing = { if (g.active) Pill("In use", goatty.accentTone) else Leads() },
                )
            }
        }
    }
}
