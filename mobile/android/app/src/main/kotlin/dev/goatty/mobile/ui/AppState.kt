package dev.goatty.mobile.ui

import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import dev.goatty.mobile.core.CellSize
import dev.goatty.mobile.ui.settings.SettingsPage
import dev.goatty.mobile.core.Core
import dev.goatty.mobile.core.CoreException
import dev.goatty.mobile.core.KeyException
import dev.goatty.mobile.core.Topic
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** Where in the app the user is. */
sealed interface Screen {
    data object Home : Screen
    data object Hosts : Screen
    data class EditHost(val id: String?) : Screen
    data class Host(val id: String) : Screen
    data class Terminal(val pane: ULong) : Screen
    data class Output(val pane: ULong, val last: Boolean, val find: String?) : Screen
    data object Keys : Screen
    data class Key(val id: String) : Screen
    data object Settings : Screen
    data class SettingsOf(val page: SettingsPage) : Screen
    data object Themes : Screen
    data object Fonts : Screen
    data object KeyBar : Screen
    data object About : Screen
}

/** The places in the navigation bar. */
val PLACES = listOf(Screen.Home, Screen.Hosts, Screen.Settings)

/** What went wrong, in the words of whoever knows. */
fun Throwable.words(): String = when (this) {
    is CoreException.NotConnected -> "This host isn't connected."
    is CoreException.Failed -> why
    is KeyException.Failed -> why
    is KeyException.Duplicate -> "You already have this key. It's called $name."
    is KeyException.NeedsPassphrase -> "This key has a passphrase. Enter it below."
    else -> message ?: javaClass.simpleName
}

/** The user closed a prompt: nothing to report. */
val Throwable.isCancel get() = this is CoreException.Cancelled || this is KeyException.Cancelled

class AppState(val core: Core, val scope: CoroutineScope) {
    val stack = mutableStateListOf<Screen>(Screen.Home)
    val messages = SnackbarHostState()

    /** The command line of a pane, after it was asked for. */
    val commandLine = MutableSharedFlow<Pair<ULong, String>>(extraBufferCapacity = 4)

    /** The size of the last terminal on screen, so a new one starts with it. */
    var lastSize by mutableStateOf<CellSize?>(null)

    val top get() = stack.last()

    /** At one of [PLACES], with the navigation bar below it. */
    val atPlace get() = stack.size == 1

    /** The last move went back, for the animation. */
    var backwards by mutableStateOf(false)
        private set

    fun go(screen: Screen) {
        backwards = false
        if (stack.last() == screen) return
        if (screen is Screen.Terminal) {
            // One terminal at a time: sessions are switched, not stacked.
            stack.removeAll { it is Screen.Terminal || it is Screen.Output }
        }
        stack.add(screen)
    }

    /** To one of [PLACES], leaving everything else. Terminals stay open. */
    fun goTo(place: Screen) {
        backwards = !atPlace || PLACES.indexOf(place) < PLACES.indexOf(stack.first())
        if (stack.size == 1 && top == place) return
        stack[0] = place
        while (stack.size > 1) stack.removeAt(stack.lastIndex)
    }

    /** The first place is where the way back ends. */
    val canGoBack get() = !atPlace || top != Screen.Home

    fun back(): Boolean {
        if (!canGoBack) return false
        if (atPlace) {
            goTo(Screen.Home)
            return true
        }
        backwards = true
        stack.removeAt(stack.lastIndex)
        return true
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

    var opening by mutableStateOf(false)
        private set

    /** A shell the user just started: it wants to be typed in. */
    var fresh: ULong? = null

    fun openPane(host: String, session: ULong?, cwd: String? = null) {
        if (opening) return
        opening = true
        val size = lastSize ?: CellSize(50u, 40u, 0u, 0u)
        run(
            {
                core.app.openPane(host, session, size, cwd).id().also { core.reread(Topic.PANES) }
            },
            done = {
                opening = false
                if (session == null) fresh = it
                go(Screen.Terminal(it))
            },
            failed = {
                opening = false
                say(it.words())
            },
        )
    }

    fun closePane(id: ULong, end: Boolean) {
        val at = core.panes.value.indexOfFirst { it.id == id }
        val next = core.panes.value.filter { it.id != id }.let { it.getOrNull(at) ?: it.lastOrNull() }
        if (top == Screen.Terminal(id)) {
            if (next != null) go(Screen.Terminal(next.id)) else back()
        }
        run({
            core.app.closePane(id, end)
            core.reread(Topic.PANES)
        })
    }
}
