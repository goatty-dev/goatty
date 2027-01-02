package dev.goatty.mobile.ui

import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import dev.goatty.mobile.core.Core
import dev.goatty.mobile.core.CoreException
import dev.goatty.mobile.core.Host
import dev.goatty.mobile.core.KeyException
import dev.goatty.mobile.core.Nearby
import dev.goatty.mobile.core.Notice
import dev.goatty.mobile.core.NoticeKind
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.Resume
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.core.Target
import dev.goatty.mobile.core.PluginCard
import dev.goatty.mobile.core.Topic
import dev.goatty.mobile.ui.hosts.computers
import dev.goatty.mobile.ui.hosts.lastUsed
import dev.goatty.mobile.ui.hosts.ways
import dev.goatty.mobile.ui.setup.Fitting
import dev.goatty.mobile.core.WorkspaceAction
import dev.goatty.mobile.ui.settings.SettingsPage
import dev.goatty.mobile.ui.settings.ShellPage
import dev.goatty.mobile.ui.terminal.TerminalState
import dev.goatty.mobile.ui.terminal.forgetLastScreen
import dev.goatty.mobile.ui.terminal.keepLastScreen
import dev.goatty.mobile.ui.ways.PairCode
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** Where in the app the user is. */
sealed interface Screen {
    data object Home : Screen
    data object Hosts : Screen
    data class EditHost(val id: String?) : Screen

    /** The ways to add one. */
    data object AddHost : Screen
    data object Scan : Screen

    /** With six digits, with the host at [address] if that's known. */
    data class Pair(val address: String = "") : Screen

    /** With a computer in the same network. */
    data class PairNearby(val computer: Nearby) : Screen

    /** How a host looks and what may be done there. [fresh]: it was paired just now. */
    data class NextSteps(val id: String, val fresh: Boolean) : Screen

    /** Several hosts were paired with one code. */
    data class Paired(val ids: List<String>, val problems: List<String>) : Screen

    /** Let another device into several hosts. */
    data object ShareHosts : Screen
    data object Import : Screen
    data class HostTailscale(val id: String) : Screen
    data object KnownHosts : Screen
    data class Host(val id: String) : Screen

    /** The open workspace with all its tabs. */
    data object Workspace : Screen

    /** The open workspace, or the way there. */
    data object Terminal : Screen
    data class Output(val pane: ULong, val last: Boolean, val find: String?) : Screen
    data object Notices : Screen
    data object Keys : Screen
    data class Key(val id: String) : Screen
    data object Settings : Screen
    data class SettingsOf(val page: SettingsPage) : Screen
    data object Themes : Screen
    data object Fonts : Screen

    /** Change a theme, or make one from it. */
    data class EditTheme(val id: String) : Screen
    data object Shortcuts : Screen
    data class Shortcut(val action: String) : Screen
    data object Backup : Screen
    data object Sync : Screen

    /** What a host shares, and what it has of its own. By the computer's id. */
    data class SyncHost(val device: String) : Screen
    data class TrustDevice(val device: String) : Screen

    // Of a host's shells: which one is [AppState.setupHost].
    data object AgentHooks : Screen
    data class ShellOf(val page: ShellPage) : Screen
    data object Prompt : Screen
    data object PromptParts : Screen
    data object Folders : Screen
    data object Health : Screen
    data object Versions : Screen
    data object Plugins : Screen
    data class Plugin(val id: String) : Screen

    /** What installing or updating it would do. */
    data class InstallPlugin(val id: String) : Screen
    data object Snippets : Screen

    /** [id] empty: a new one, with [line] in it. */
    data class EditSnippet(val plugin: String, val id: String, val line: String = "") : Screen
    data object Aliases : Screen
    data class EditAlias(val suffix: Boolean, val name: String?) : Screen
    data object FoundAliases : Screen
    data object Expansions : Screen
    data class EditExpansion(val plugin: String, val id: String) : Screen
    data object Commands : Screen
    data class EditCommand(val action: String?) : Screen
    data object KeyBar : Screen
    data object About : Screen
}

/** The places in the navigation bar. */
val PLACES = listOf(Screen.Home, Screen.Hosts, Screen.Settings)

/** What went wrong, in the words of whoever knows. */
fun Throwable.words(): String = when (this) {
    is CoreException.NotConnected -> "This host isn't connected."
    is CoreException.TailscaleOff -> listOfNotNull("Tailscale is off on this phone.", near).joinToString(" ")
    is CoreException.NotReached -> why
    is CoreException.Failed -> why
    is KeyException.Failed -> why
    is KeyException.Duplicate -> "You already have this key. It's called $name."
    is KeyException.NeedsPassphrase -> "Enter the key's passphrase."
    else -> message ?: javaClass.simpleName
}

/** The user closed a prompt: nothing to report. */
val Throwable.isCancel get() = this is CoreException.Cancelled || this is KeyException.Cancelled

/** A question about workspaces, over whatever is on screen. */
sealed interface Asking {
    data class NewWorkspace(val host: String?) : Asking
    data class Rename(val uid: String, val name: String) : Asking
    data class Close(val uid: String, val name: String) : Asking

    /** Leave [host] out of the open workspace. */
    data class DetachHost(val host: String) : Asking
}

/** What the search looks through. */
enum class Finder { EVERYTHING, WORKSPACES, HOSTS }

class AppState(val core: Core, val scope: CoroutineScope) {
    val stack = mutableStateListOf<Screen>(Screen.Home)
    val messages = SnackbarHostState()
    val lock = Lock(core.settings.value.appLock)

    /** The command line of a pane, after it was asked for. */
    val commandLine = MutableSharedFlow<Pair<ULong, String>>(extraBufferCapacity = 4)

    /** The terminal on screen. */
    var terminal: TerminalState? = null

    /** Hosts the user disconnected: nobody contacts them again but the user. */
    val left = mutableSetOf<String>()

    var asking by mutableStateOf<Asking?>(null)
    var finder by mutableStateOf<Finder?>(null)

    /** A code to pair with, until it's answered. */
    var code by mutableStateOf<PairCode?>(null)

    /** A new host whose form is about to open, filled in from a code. */
    var draft: Host? = null
        set(value) {
            field = value
            // The form may be open already.
            if (value != null) drafts++
        }

    /** Counts what came for the form. */
    var drafts by mutableIntStateOf(0)
        private set

    /** Notices over the app now, newest first. */
    val toasts = mutableStateListOf<Notice>()

    val top get() = stack.last()

    /** At one of [PLACES], with the navigation bar below it. */
    val atPlace get() = stack.size == 1

    /** The last move went back, for the animation. */
    var backwards by mutableStateOf(false)
        private set

    // ---- moving around ----

    /** List and page are next to each other. */
    var pairs by mutableStateOf(false)

    /** The list that the page on top belongs to. */
    val listAt: Int get() {
        val at = stack.indexOfLast { it == Screen.Hosts || it == Screen.Settings }
        return if (at >= 0 && stack.drop(at + 1).none { it.whole }) at else -1
    }

    private val Screen.whole get() = this == Screen.Workspace || this == Screen.Terminal || this is Screen.Output || this == Screen.Notices

    /** What a list leads to, not what a page leads to. */
    private val Screen.listed get() = when (this) {
        is Screen.Host, is Screen.SettingsOf, Screen.Keys, Screen.About, is Screen.ShellOf, Screen.Prompt, Screen.Plugins, Screen.Backup, Screen.Sync,
        Screen.Snippets, Screen.Aliases, Screen.Expansions, Screen.Commands,
        -> true
        Screen.AddHost -> true
        else -> false
    }

    fun go(screen: Screen) {
        wanted = false
        move(screen)
    }

    val aim = Aim()

    /** To [screen], and there to the setting called [title]. */
    fun aimAt(title: String, screen: Screen) {
        aim.at = title
        go(screen)
    }

    private fun move(screen: Screen) {
        backwards = false
        if (stack.last() == screen) return
        if (screen == Screen.Terminal) {
            // There's one terminal: what lies over it was left for it.
            val at = stack.indexOf(Screen.Terminal)
            if (at >= 0) {
                while (stack.lastIndex > at) stack.removeAt(stack.lastIndex)
                return
            }
        }
        if (pairs && screen.listed) {
            // Next to its list, one page takes the place of another.
            val at = listAt
            if (at >= 0) while (stack.lastIndex > at) stack.removeAt(stack.lastIndex)
        }
        stack.add(screen)
    }

    /** To [screen], and from there back to where the steps before it began. */
    fun replace(screen: Screen) {
        while (stack.size > 1 && top.isStep) stack.removeAt(stack.lastIndex)
        go(screen)
    }

    /** Hosts have been added or changed: out of the form, and to [host] if it's of interest now. */
    fun toHosts(host: String? = null) {
        val changed = (top as? Screen.EditHost)?.id != null
        while (stack.size > 1 && (top.isStep || top is Screen.EditHost)) stack.removeAt(stack.lastIndex)
        when {
            host != null -> go(Screen.Host(host))
            !changed && Screen.Hosts !in stack -> goTo(Screen.Hosts)
        }
    }

    /** To one of [PLACES], leaving everything else. Terminals stay open. */
    fun goTo(place: Screen) {
        wanted = false
        backwards = !atPlace || PLACES.indexOf(place) < PLACES.indexOf(stack.first())
        if (stack.size == 1 && top == place) return
        stack[0] = place
        while (stack.size > 1) stack.removeAt(stack.lastIndex)
    }

    /** The first place is where the way back ends. */
    val canGoBack get() = !atPlace || top != Screen.Home

    fun back(): Boolean {
        if (!canGoBack) return false
        aim.at = null
        if (top == Screen.Terminal) {
            // Only the way there is given up: what's open stays open.
            if (wanted || core.workspace.value == null) core.app.stopOpening()
            resuming = null
        }
        wanted = false
        // The page next to a list is no step of its own.
        if (pairs && listAt >= 0 && stack.lastIndex == listAt + 1) stack.removeAt(stack.lastIndex)
        if (atPlace) {
            goTo(Screen.Home)
            return true
        }
        backwards = true
        stack.removeAt(stack.lastIndex)
        return true
    }

    /** From the terminal up to all the tabs, and from there back to where one came from. */
    fun toWorkspace() {
        if (top != Screen.Terminal) return go(Screen.Workspace)
        if (wanted) core.app.stopOpening()
        resuming = null
        wanted = false
        backwards = true
        stack.removeAt(stack.lastIndex)
        if (top != Screen.Workspace) stack.add(Screen.Workspace)
    }

    fun say(text: String) {
        scope.launch {
            messages.currentSnackbarData?.dismiss()
            messages.showSnackbar(text)
        }
    }

    /** Something that waits for the network or the disk. */
    fun <T> run(work: () -> T, done: (T) -> Unit = {}, failed: (Throwable) -> Unit = { if (!it.isCancel) say(it.words()) }) {
        scope.launch {
            val result = withContext(Dispatchers.IO) { runCatching(work) }
            result.onSuccess(done).onFailure(failed)
        }
    }

    // ---- how the shells are set up ----

    /** The host the settings are about, once one was picked. */
    private var pickedHost by mutableStateOf<String?>(null)

    /** That one, or the one the user is on, or was on last. */
    var setupHost: String?
        get() {
            val hosts = core.hosts.value
            pickedHost?.let { p -> if (hosts.any { it.host.id == p }) return p }
            val ws = core.workspace.value
            return ws?.tabs?.find { it.id == ws.active }?.hostId
                ?: hosts.computers().maxWithOrNull(compareBy({ it.phase == Phase.Connected }, { hosts.lastUsed(it) }))?.host?.id
        }
        set(value) {
            pickedHost = value
        }

    /** One change after the other: each starts from what the last one left. */
    private val editing = Dispatchers.IO.limitedParallelism(1)

    /** Change how a host is set up. The core saves it a moment later. */
    fun edit(failed: (Throwable) -> Unit = { say(it.words()) }, done: () -> Unit = {}, work: () -> Unit) {
        scope.launch {
            withContext(editing) { runCatching { work(); core.reread(Topic.SETUP) } }.onSuccess { done() }.onFailure(failed)
        }
    }

    /** How much is under way with the settings that hosts share. */
    var syncing by mutableIntStateOf(0)

    /** goatty's own plugins on a host are being completed. */
    var fitting by mutableStateOf<Fitting?>(null)
        private set

    /** Why that didn't work, by host. */
    var unfit by mutableStateOf(emptyMap<String, String>())
        private set

    /** Put what [plugins] use on the host, one after the other, and give it to the shells that run there. */
    fun installTools(host: String, plugins: List<PluginCard>) {
        if (fitting != null || plugins.isEmpty()) return
        val names = plugins.map { it.name }
        fitting = Fitting(host, names, 0)
        unfit -= host
        scope.launch {
            val why = mutableListOf<String>()
            for ((i, p) in plugins.withIndex()) {
                fitting = Fitting(host, names, i)
                withContext(Dispatchers.IO) {
                    runCatching {
                        core.app.installTool(host, p.id)
                        core.reread(Topic.SETUP)
                    }
                }.onFailure { why += it.words() }
            }
            fitting = null
            if (why.isNotEmpty()) unfit += host to why.distinct().joinToString("\n")
            if (why.size < plugins.size) run({ core.app.reloadShells(host) }, { say("Your shells use it now") })
        }
    }

    /** Give running shells the new settings too. */
    fun reloadShells(vararg hosts: String) = run({ hosts.map { core.app.reloadShells(it) }.sum() }, done = { n ->
        say(if (n == 0u) "No shells to reload" else if (n == 1u) "Reloaded 1 shell" else "Reloaded $n shells")
    })

    // ---- workspaces ----

    /** The user asked to go somewhere and hasn't moved since: the app may take them there. */
    var wanted by mutableStateOf(false)
        private set

    /** What the app opened by itself, until it's there. */
    var resuming by mutableStateOf<Resume?>(null)

    fun open(target: Target) {
        run({
            core.app.open(target)
            core.reread(Topic.WORKSPACES)
        }, done = {
            wanted = true
            move(Screen.Terminal)
        })
    }

    /** What the terminal does as soon as there is one. */
    var due by mutableStateOf<String?>(null)

    /** Do [action] in the terminal: the one that's open, or a new shell. */
    fun inTerminal(action: String) {
        due = action
        if (core.workspace.value != null) go(Screen.Terminal) else setupHost?.let { open(Target.Shell(it, null)) }
    }

    /** All the tabs of a workspace. Its hosts connect meanwhile: one of the tabs is next. */
    fun look(uid: String) = run({
        core.app.open(Target.Workspace(uid, null))
        core.reread(Topic.WORKSPACES)
    }, done = { go(Screen.Workspace) })

    /** The workspace that was asked for is there. */
    fun arrived() {
        if (!wanted) return
        wanted = false
        if (top is Screen.Host) move(Screen.Terminal)
    }

    /** The host needs something before it can be used, which its page is for. */
    fun showHost(id: String) {
        if (!wanted || top != Screen.Terminal) return
        move(Screen.Host(id))
    }

    fun lookAround() = run({
        core.app.lookAround()
        core.reread(Topic.WORKSPACES)
    }, done = {
        wanted = true
        move(Screen.Terminal)
    })

    private val actions = Channel<WorkspaceAction>(Channel.UNLIMITED)

    init {
        scope.launch(Dispatchers.IO) { for (a in actions) runCatching { core.app.act(a) }.onFailure { say(it.words()) }.also { core.reread(Topic.WORKSPACES) } }
    }

    /** Change the open workspace. What starts or ends something waits for its host, the rest is quick and stays in order. */
    fun act(action: WorkspaceAction) {
        when (action) {
            is WorkspaceAction.NewTab, is WorkspaceAction.DuplicateTab, is WorkspaceAction.Split, WorkspaceAction.NewFloating,
            is WorkspaceAction.CloseTab, is WorkspaceAction.CloseOthers, is WorkspaceAction.EndDetached, WorkspaceAction.ClosePane,
            -> run({
                core.app.act(action)
                core.reread(Topic.WORKSPACES)
            })
            else -> actions.trySend(action)
        }
    }

    /** Several that belong together, one after the other. */
    fun actAll(all: List<WorkspaceAction>) = run({
        for (a in all) core.app.act(a)
        core.reread(Topic.WORKSPACES)
    })

    /** One of goatty's actions that needs no terminal. False: it isn't one. */
    fun does(name: String): Boolean {
        when (name) {
            "open_settings" -> go(Screen.Settings)
            "reload_shells" -> setupHost?.let(::reloadShells) ?: say("There's no host yet.")
            "switch_workspace" -> goTo(Screen.Home)
            "command_palette" -> finder = Finder.EVERYTHING
            "connect_to_host" -> if (core.hosts.value.isEmpty()) go(Screen.AddHost) else finder = Finder.HOSTS
            "new_workspace" -> asking = Asking.NewWorkspace(core.workspace.value?.hosts?.firstOrNull()?.hostId)
            "next_workspace", "previous_workspace" -> {
                run({ core.app.stepWorkspace(if (name == "next_workspace") 1 else -1).also { core.reread(Topic.WORKSPACES) } }, done = {
                    if (it) move(Screen.Terminal) else say("There's no other workspace.")
                })
            }
            "rename_workspace" -> core.workspace.value?.let { asking = Asking.Rename(it.uid, it.name) }
            "close_workspace" -> core.workspace.value?.let { asking = Asking.Close(it.uid, it.name) }
            "show_recent_notifications" -> go(Screen.Notices)
            "press_notification_button" -> toasts.firstOrNull()?.let(::follow) ?: core.notices.value.firstOrNull()?.let(::follow) ?: say("No notifications")
            "dismiss_notifications" -> dismissAll()
            else -> return false
        }
        return true
    }

    // ---- notices ----

    fun dismissAll() {
        toasts.clear()
        run({
            core.app.dismissNotices()
            core.reread(Topic.WORKSPACES)
        })
    }

    /** To where a notice came from. */
    fun follow(n: Notice) {
        toasts.removeAll { it.key == n.key }
        open(Target.Session(n.hostId, n.session))
    }

    fun toast(n: Notice) {
        toasts.removeAll { it.key == n.key }
        toasts.add(0, n)
        while (toasts.size > MOST_TOASTS) toasts.removeAt(toasts.lastIndex)
        scope.launch {
            // Somebody who waits stays until it's answered.
            delay(if (n.kind == NoticeKind.WAITING) 20_000 else 7_000)
            toasts.remove(n)
        }
    }

    // ---- coming in ----

    private var started = false

    /** What a notification or a link asked for while the app was locked. */
    private var asked: (() -> Unit)? = null

    fun enter(what: () -> Unit) {
        // The place somebody pointed at comes before the one of last time.
        started = true
        if (lock.locked) asked = what else what()
    }

    /** Where the app goes by itself, once it may. */
    fun start() {
        asked?.let {
            asked = null
            it()
            return
        }
        if (started) return
        started = true
        val pinned = core.settings.value.pinned != null
        val resume = core.app.resume()
        if (resume == null) forgetLastScreen(core)
        // Whoever left from the start screen comes back to it.
        if (resume == null || !(pinned || core.prefs.getBoolean(IN_TERMINAL, false))) return
        resuming = resume
        run({
            core.app.open(Target.Workspace(resume.uid, resume.tab))
            core.reread(Topic.WORKSPACES)
        }, done = {
            wanted = true
            move(Screen.Terminal)
        })
    }

    // ---- the background ----

    /** The connections were closed after a while in the background. */
    private var rested = false

    fun rest() {
        rested = true
        run(core.app::rest)
    }

    /** The user said so: nothing connects again by itself. */
    fun disconnectAll() {
        val on = core.hosts.value.computers().filter { it.phase != Phase.Idle }.map { it.host.id }
        left += on.flatMap { id -> core.hosts.value.ways(id).map { it.host.id } }
        run({ on.forEach(core.app::disconnect) })
    }

    /** The app is on screen again. */
    fun returned(settings: Settings) {
        if (!rested) return
        rested = false
        if (Screen.Terminal !in stack) return
        // It connects again by itself, unless that was too long ago to still be of interest.
        val resume = core.app.resume()
        if (resume != null) resuming = resume else {
            goTo(Screen.Home)
            run(core.app::leaveWorkspace)
        }
    }

    /** The app leaves the screen. */
    fun leave() {
        // It never got past the lock: where it was last time still counts.
        if (!started || asked != null) return
        core.prefs.edit().putBoolean(IN_TERMINAL, Screen.Terminal in stack).apply()
        val terminal = terminal
        if (top == Screen.Terminal && terminal != null && core.workspace.value != null) keepLastScreen(core, terminal) else if (Screen.Terminal !in stack) forgetLastScreen(core)
    }

    private companion object {
        const val IN_TERMINAL = "in_terminal"
        const val MOST_TOASTS = 3

        /** Steps on the way to a new host. */
        val Screen.isStep get() = this == Screen.AddHost || this == Screen.Scan || this is Screen.Pair || this is Screen.PairNearby || this == Screen.Import ||
            (this is Screen.NextSteps && fresh) || this is Screen.Paired
    }
}
