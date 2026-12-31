package dev.goatty.mobile.ui.settings

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.BackupContents
import dev.goatty.mobile.core.DesktopSettings
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.SetupState
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.Choice
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Leads
import dev.goatty.mobile.ui.Notice
import dev.goatty.mobile.ui.Option
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.SwitchItem
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.hosts.computers
import dev.goatty.mobile.ui.hosts.icon
import dev.goatty.mobile.ui.hosts.nameOf
import dev.goatty.mobile.ui.setup.rememberOpenText
import dev.goatty.mobile.ui.setup.rememberSaveText
import dev.goatty.mobile.ui.setup.rememberSetup

@Composable
fun BackupScreen(state: AppState) {
    val app = state.core.app
    val hosts by state.core.hosts.collectAsStateWithLifecycle()
    val (host, setup) = rememberSetup(state)
    val name = host?.let { hosts.nameOf(it.host) }
    val ready = setup?.state == SetupState.Ready
    var withHost by remember { mutableStateOf(true) }
    var picking by remember { mutableStateOf(false) }
    var restoring by remember { mutableStateOf<Pair<String, BackupContents>?>(null) }
    var desktop by remember { mutableStateOf<Pair<String, DesktopSettings>?>(null) }
    val save = rememberSaveText(state)
    val open = rememberOpenText(state) { _, text -> state.run({ app.readBackup(text) }, { restoring = text to it }) }

    Page("Backup", { state.back() }) {
        SectionTitle("Save")
        Group {
            if (ready) SwitchItem("With the shell's settings", "Of $name", withHost) { withHost = it }
            Item("Save to a file", "No passwords, keys or hosts are in it", R.drawable.ic_save, onClick = {
                state.run({ app.exportSettings(setup?.hostId?.takeIf { ready && withHost }) }, { save("goatty-settings.json", it) })
            })
        }
        SectionTitle("Bring in")
        Group {
            Item("Restore from a file", "One of this app, or of goatty on a computer", R.drawable.ic_upload, onClick = open, trailing = { Leads() })
            Item("Copy from a computer", "Theme, shortcuts and custom commands", R.drawable.ic_monitor, onClick = { picking = true }, trailing = { Leads() })
        }
        SectionTitle("Undo")
        Group { Item("Earlier versions", "Of a host's shell settings", R.drawable.ic_history, onClick = { state.go(Screen.Versions) }, trailing = { Leads() }) }
    }

    if (picking) {
        val there = hosts.computers().filter { it.phase == Phase.Connected }
        if (there.isEmpty()) Ask("No computer is connected", null, {}, { picking = false }, dismiss = "Close") { Body("Connect to the one you use goatty on, then try again.") }
        else Choice("Copy from", there.map { Option(it.host.id, hosts.nameOf(it.host), null, it.icon()) }, null, { picking = false }) { id -> state.run({ app.lookAtDesktop(id) }, { desktop = id to it }) }
    }
    desktop?.let { (id, found) ->
        DesktopQuestion(found, { desktop = null }) { theme, shortcuts, commands ->
            desktop = null
            state.run({
                app.useDesktop(id, theme, shortcuts, commands)
                state.core.reread(Topic.SETTINGS)
            }, { state.say("Copied to this phone") })
        }
    }
    restoring?.let { (text, found) ->
        RestoreQuestion(found, name.takeIf { ready }, { restoring = null }) { here, there ->
            restoring = null
            state.run({
                app.restoreSettings(text, here, setup?.hostId.takeIf { there })
                state.core.reread(Topic.SETTINGS)
                state.core.reread(Topic.SETUP)
            }, { state.say("Restored") })
        }
    }
}

@Composable
fun DesktopQuestion(d: DesktopSettings, onDismiss: () -> Unit = {}, onUse: (Boolean, Boolean, Boolean) -> Unit = { _, _, _ -> }) {
    var theme by remember { mutableStateOf(true) }
    var shortcuts by remember { mutableStateOf(d.shortcuts > 0u) }
    var commands by remember { mutableStateOf(d.commands > 0u) }
    Ask("Copy to this phone", "Copy", { onUse(theme, shortcuts, commands) }, onDismiss, enabled = theme || shortcuts || commands) {
        Group {
            SwitchItem("Theme", d.theme, theme) { theme = it }
            SwitchItem("Shortcuts", count(d.shortcuts.toInt(), "change", "None changed"), shortcuts, enabled = d.shortcuts > 0u) { shortcuts = it }
            SwitchItem("Custom commands", count(d.commands.toInt(), "command", "None there"), commands, enabled = d.commands > 0u) { commands = it }
        }
    }
}

@Composable
fun RestoreQuestion(b: BackupContents, host: String?, onDismiss: () -> Unit = {}, onRestore: (Boolean, Boolean) -> Unit = { _, _ -> }) {
    var here by remember { mutableStateOf(b.app) }
    var there by remember { mutableStateOf(b.host && !b.app && host != null) }
    Ask("Use these settings?", "Restore", { onRestore(here, there) }, onDismiss, enabled = here || there) {
        Group {
            if (b.app) SwitchItem("This app", "Replaces how it looks and works now", here) { here = it }
            if (b.host) SwitchItem("The shell", if (host == null) "Connect to its host first" else "Replaces the settings on $host", there, enabled = host != null) { there = it }
        }
        if (b.problems.isNotEmpty()) Notice(goatty.warningTone, "Not all of it is understood", b.problems.take(3).joinToString("\n"), R.drawable.ic_triangle_alert)
    }
}
