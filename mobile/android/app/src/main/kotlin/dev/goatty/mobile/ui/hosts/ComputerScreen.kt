package dev.goatty.mobile.ui.hosts

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.DaemonProblem
import dev.goatty.mobile.core.FailureKind
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.LoginWay
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.SessionView
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.Card
import dev.goatty.mobile.ui.Code
import dev.goatty.mobile.ui.Dot
import dev.goatty.mobile.ui.IconAction
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Line
import dev.goatty.mobile.ui.Notice
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.PrimaryButton
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.Screen
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.Spinner
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.words
import kotlinx.coroutines.delay

/** What the page can do; empty in previews and screenshots. */
class ComputerActions(
    val connect: () -> Unit = {},
    val disconnect: () -> Unit = {},
    val install: (endSessions: Boolean) -> Unit = {},
    val forgetHostKey: () -> Unit = {},
    val setUpKey: () -> Unit = {},
    val open: (SessionView) -> Unit = {},
    val shell: () -> Unit = {},
    val end: (SessionView) -> Unit = {},
    val edit: () -> Unit = {},
    val back: () -> Unit = {},
)

@Composable
fun ComputerScreen(state: AppState, id: String) {
    val hosts by state.core.hosts.collectAsStateWithLifecycle()
    val view = hosts.find { it.host.id == id }
    if (view == null) {
        LaunchedEffect(Unit) { state.back() }
        return
    }
    var keyBusy by remember { mutableStateOf(false) }
    // A download's progress comes without a word.
    if (view.phase is Phase.Installing) {
        LaunchedEffect(Unit) {
            while (true) {
                delay(250)
                state.core.changed(Topic.HOSTS)
            }
        }
    }
    val app = state.core.app
    ComputerPage(
        view, keyBusy,
        ComputerActions(
            connect = { app.connect(id) },
            disconnect = { state.run({ app.disconnect(id) }) },
            install = { app.installDaemon(id, it) },
            forgetHostKey = { state.run({ app.forgetHostKey(id) }, { app.connect(id) }) },
            setUpKey = {
                keyBusy = true
                state.run(
                    { app.setUpKey(id, view.host.key).also { state.core.reread(Topic.KEYS) } },
                    done = {
                        keyBusy = false
                        state.say("“${it.name}” logs in to ${view.host.label} from now on.")
                    },
                    failed = {
                        keyBusy = false
                        state.say(it.words())
                    },
                )
            },
            open = { s -> if (s.pane != null) state.go(Screen.Terminal(s.pane!!)) else state.openPane(id, s.id) },
            shell = { state.openPane(id, null) },
            end = { s -> state.run({ app.endSession(id, s.id); state.core.reread(Topic.PANES) }) },
            edit = { state.go(Screen.EditComputer(id)) },
            back = { state.back() },
        ),
        opening = state.opening, title = hosts.nameOf(view.host),
    )
}

@Composable
fun ComputerPage(view: HostView, keyBusy: Boolean, act: ComputerActions, opening: Boolean = false, title: String = view.host.label) {
    var ask by remember { mutableStateOf<Any?>(null) }
    val phase = view.phase
    Page(
        title, onBack = act.back,
        actions = {
            if (phase == Phase.Connected || phase is Phase.Reconnecting || phase is Phase.NeedsUser) {
                IconAction(R.drawable.ic_unlink, "Disconnect") { act.disconnect() }
            }
            IconAction(R.drawable.ic_pencil, "Edit", onClick = act.edit)
        },
        bottom = when (phase) {
            Phase.Connected -> { { PrimaryButton(if (opening) "Opening…" else "New shell", Modifier.fillMaxWidth(), !opening, act.shell) } }
            Phase.Idle -> { { PrimaryButton("Connect", Modifier.fillMaxWidth(), onClick = act.connect) } }
            Phase.Connecting -> { { QuietButton("Cancel", Modifier.fillMaxWidth(), onClick = act.disconnect) } }
            else -> null
        },
    ) {
        Row(Modifier.padding(horizontal = 4.dp), Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
            if (phase == Phase.Connecting || phase is Phase.Reconnecting) Spinner(12.dp) else Dot(view.color())
            Text(
                listOfNotNull(view.words().takeIf { phase != Phase.Connected } ?: "Connected", view.host.route, view.rttMs?.takeIf { phase == Phase.Connected }?.let { "$it ms" }).joinToString(" · "),
                color = goatty.muted.c, style = MaterialTheme.typography.bodyMedium,
            )
        }
        when (phase) {
            is Phase.Failed -> Failure(view, phase, act) { ask = "host key" }
            is Phase.NeedsUser -> Notice(goatty.warningTone, "Sign in again", "The connection dropped, and the computer wants a password. ${phase.why}", R.drawable.ic_key_round) {
                PrimaryButton("Sign in", onClick = act.connect)
            }
            is Phase.Reconnecting -> if (phase.why.isNotEmpty()) Body(phase.why, goatty.muted.c)
            is Phase.NeedsDaemon -> Daemon(view, phase, act) { ask = "end sessions" }
            is Phase.Installing -> Card {
                Item(phase.step.words(), if (phase.total > 0u) "${size(phase.done)} of ${size(phase.total)}" else "This takes a moment.", trailing = { Spinner() })
                if (phase.total > 0u) LinearProgressIndicator({ (phase.done.toFloat() / phase.total.toFloat()).coerceIn(0f, 1f) }, Modifier.fillMaxWidth())
            }
            else -> {}
        }
        if (phase == Phase.Connected) {
            if (view.updateAvailable) {
                Notice(goatty.accentTone, "goattyd ${view.daemonVersion} can be updated", "Your sessions keep running.", R.drawable.ic_download) {
                    QuietButton("Update") { act.install(false) }
                }
            }
            val saved = if (view.host.hasPassword) " A password is still saved; you can remove it under Edit." else ""
            // Only what this login showed: a saved key may not be welcome there anymore.
            when {
                view.login == LoginWay.NOTHING -> Body("This computer lets you in without a key or a password.", goatty.muted.c)
                view.host.key == null -> Notice(
                    goatty.accentTone, "Log in without a password",
                    "goatty makes a key inside this phone's secure hardware, adds its public half to ~/.ssh/authorized_keys and checks that it works.", R.drawable.ic_shield_check,
                ) { PrimaryButton(if (keyBusy) "Setting up…" else "Set up a key for me", enabled = !keyBusy, onClick = act.setUpKey) }
                view.login == LoginWay.KEY -> Body("Logs in with a key, no password needed.$saved", goatty.muted.c)
                view.login == LoginWay.KEY_AND_MORE -> Body("Logs in with a key, and asks for more.", goatty.muted.c)
                view.login == LoginWay.PASSWORD -> Notice(
                    goatty.warningTone, "The key didn't log you in",
                    "The password did. Maybe the key isn't in ~/.ssh/authorized_keys there anymore: goatty can add it again and check that it works.", R.drawable.ic_key_round,
                ) { PrimaryButton(if (keyBusy) "Setting up…" else "Set up the key again", enabled = !keyBusy, onClick = act.setUpKey) }
            }
        }
        if (view.sessions.isNotEmpty()) {
            SectionTitle("Sessions")
            Card {
                view.sessions.sortedByDescending { it.id }.forEachIndexed { i, s ->
                    if (i > 0) Line()
                    Item(
                        s.name(), s.detail(), if (s.pane != null) R.drawable.ic_square_terminal else R.drawable.ic_terminal,
                        iconTint = if (s.pane != null) goatty.accent.c else goatty.muted.c, detailLines = 1,
                        onClick = if (phase == Phase.Connected || s.pane != null) { { act.open(s) } } else null,
                        trailing = { if (phase == Phase.Connected) IconAction(R.drawable.ic_x, "End ${s.name()}") { ask = s } },
                    )
                }
            }
        } else if (phase == Phase.Connected && view.sessionsAt != null) {
            Body("Nothing is running there. Start a shell: it keeps running when you leave.", goatty.muted.c)
        }
        if (phase == Phase.Connected) {
            Text(
                listOfNotNull(view.hostname, view.os, view.daemonVersion?.let { "goattyd $it" }).joinToString(" · "),
                Modifier.padding(horizontal = 4.dp), goatty.faint.c, style = MaterialTheme.typography.bodySmall,
            )
        }
    }
    when (val a = ask) {
        is SessionView -> Ask("End “${a.name()}”?", "End it", { ask = null; act.end(a) }, { ask = null }, danger = true) {
            Body("The shell and everything running in it stop, on all your devices.")
        }
        "host key" -> Ask("Trust the new key?", "Forget the old key", { ask = null; act.forgetHostKey() }, { ask = null }, danger = true) {
            Body("Only do this if you know why ${view.host.label} has a new key: it was installed again, or its SSH keys were replaced.")
            Body("goatty then shows you the new key before it connects.")
        }
        "end sessions" -> Ask("Update and end running sessions?", "End them and update", { ask = null; act.install(true) }, { ask = null }, danger = true) {
            Body("The goattyd that's running is too old to hand its sessions over. Everything running in them stops.")
        }
    }
}

@Composable
private fun Failure(view: HostView, phase: Phase.Failed, act: ComputerActions, onHostKey: () -> Unit) {
    when (phase.kind) {
        FailureKind.HOST_KEY_CHANGED -> Notice(
            goatty.dangerTone, "This may not be your computer",
            "It shows another key than the last time. Someone could be listening in, or the computer was installed again. goatty didn't log in and sent no password.",
            R.drawable.ic_triangle_alert,
        ) {
            QuietButton("Stay away", onClick = act.back)
            QuietButton("It has a new key", danger = true, onClick = onHostKey)
        }
        FailureKind.DENIED -> Notice(goatty.dangerTone, "The login was refused", phase.why, R.drawable.ic_key_round) {
            PrimaryButton("Try again", onClick = act.connect)
            QuietButton("Edit", onClick = act.edit)
        }
        FailureKind.NETWORK -> Notice(goatty.dangerTone, "Can't reach ${view.host.address}", phase.why, R.drawable.ic_globe) {
            PrimaryButton("Try again", onClick = act.connect)
            QuietButton("Edit", onClick = act.edit)
        }
        FailureKind.OTHER -> Notice(goatty.dangerTone, "That didn't work", phase.why, R.drawable.ic_circle_x) {
            PrimaryButton("Try again", onClick = act.connect)
        }
    }
}

@Composable
private fun Daemon(view: HostView, phase: Phase.NeedsDaemon, act: ComputerActions, onEnd: () -> Unit) {
    val available = phase.size
    when (val problem = phase.problem) {
        DaemonProblem.NotInstalled -> {
            Notice(
                goatty.accentTone, "Install goattyd on ${view.host.label}?",
                "goattyd is the small program that keeps your terminals running there. It goes into ~/.local/share/goatty, needs no administrator rights and opens no port.",
                R.drawable.ic_package,
            )
            if (available != null) {
                Body("For ${phase.system}, ${size(available)}. The computer downloads it from goatty's releases and checks it. If it can't, this phone does.", goatty.muted.c)
                PrimaryButton("Install goattyd", Modifier.fillMaxWidth()) { act.install(false) }
            } else {
                Body("There's no ready-made goattyd for ${phase.system.ifEmpty { "this system" }}. Install it there yourself, then try again.")
                PrimaryButton("Try again", Modifier.fillMaxWidth(), onClick = act.connect)
            }
        }
        is DaemonProblem.TooOld -> {
            Notice(goatty.warningTone, "goattyd ${problem.version.orEmpty()} is too old for this app", "It has to be updated on ${view.host.label} first.", R.drawable.ic_download)
            if (available != null) {
                PrimaryButton("Update goattyd", Modifier.fillMaxWidth()) { act.install(false) }
                QuietButton("Update and end running sessions", Modifier.fillMaxWidth(), danger = true, onClick = onEnd)
            } else {
                Code("goatty update")
            }
        }
        is DaemonProblem.TooNew -> Notice(
            goatty.warningTone, "Update this app", "goattyd ${problem.version.orEmpty()} on ${view.host.label} speaks a newer language than this version of the app.", R.drawable.ic_download,
        ) { QuietButton("Try again", onClick = act.connect) }
    }
}
