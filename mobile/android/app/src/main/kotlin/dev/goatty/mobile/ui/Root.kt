package dev.goatty.mobile.ui

import android.app.Activity
import android.content.ClipData
import android.content.Context
import android.view.HapticFeedbackConstants
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ShortNavigationBar
import androidx.compose.material3.ShortNavigationBarItem
import androidx.compose.material3.ShortNavigationBarItemDefaults
import androidx.compose.material3.Snackbar
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.BuildConfig
import dev.goatty.mobile.R
import dev.goatty.mobile.core.PaneEvent
import dev.goatty.mobile.ui.hosts.EditHostScreen
import dev.goatty.mobile.ui.hosts.HomeScreen
import dev.goatty.mobile.ui.hosts.HostScreen
import dev.goatty.mobile.ui.hosts.HostsScreen
import dev.goatty.mobile.ui.hosts.Questions
import dev.goatty.mobile.ui.keys.KeyScreen
import dev.goatty.mobile.ui.keys.KeysScreen
import dev.goatty.mobile.ui.settings.AboutScreen
import dev.goatty.mobile.ui.settings.FontsScreen
import dev.goatty.mobile.ui.settings.KeyBarScreen
import dev.goatty.mobile.ui.settings.SettingsOfScreen
import dev.goatty.mobile.ui.settings.SettingsScreen
import dev.goatty.mobile.ui.settings.ThemesScreen
import dev.goatty.mobile.ui.terminal.OutputScreen
import dev.goatty.mobile.ui.terminal.TerminalScreen

@Composable
fun Root(state: AppState) {
    val core = state.core
    val dark = isSystemInDarkTheme()
    LaunchedEffect(dark) {
        core.app.setSystemDark(dark)
        core.reread(dev.goatty.mobile.core.Topic.SETTINGS)
    }
    val colors by core.colors.collectAsStateWithLifecycle()
    val view = LocalView.current
    val context = LocalContext.current
    SideEffect {
        val window = (context as? Activity)?.window ?: return@SideEffect
        WindowCompat.getInsetsController(window, view).run {
            isAppearanceLightStatusBars = !colors.dark
            isAppearanceLightNavigationBars = !colors.dark
        }
    }
    LaunchedEffect(Unit) {
        core.events.collect { (pane, event) -> state.happened(context, pane, event) { view.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS) } }
    }

    GoattyTheme(colors) {
        BackHandler(state.canGoBack) { state.back() }
        val saved = rememberSaveableStateHolder()
        // A screen keeps its state under others, not after it was left: opened again, it starts anew.
        val open = state.stack.map { it.key }
        var kept by rememberSaveable { mutableStateOf(open) }
        LaunchedEffect(open) {
            (kept - open.toSet() - TERMINAL - PLACES.map { it.key }.toSet()).forEach(saved::removeState)
            kept = open
        }
        Box(Modifier.fillMaxSize().background(goatty.bg.c)) {
            AnimatedContent(
                state.top to state.atPlace, Modifier.fillMaxSize(),
                transitionSpec = {
                    val side = if (state.backwards) -1 else 1
                    (fadeIn(tween(180)) + slideInHorizontally(tween(220)) { side * it / 12 }) togetherWith
                        (fadeOut(tween(120)) + slideOutHorizontally(tween(220)) { -side * it / 12 })
                },
                // Switching sessions keeps the terminal's view, and its keyboard. The navigation bar stays where it is.
                contentKey = { (screen, place) -> if (place) PLACE else screen.key },
                label = "screen",
            ) { (screen, place) ->
                if (place) {
                    Column {
                        AnimatedContent(
                            screen, Modifier.weight(1f).consumeWindowInsets(WindowInsets.navigationBars),
                            transitionSpec = { fadeIn(tween(160)) togetherWith fadeOut(tween(90)) }, contentKey = { it.key }, label = "place",
                        ) { saved.SaveableStateProvider(it.key) { Show(state, it) } }
                        Places(screen, state::goTo)
                    }
                } else {
                    saved.SaveableStateProvider(screen.key) { Show(state, screen) }
                }
            }
            // Over a terminal, the bottom is where one types.
            val low = state.top !is Screen.Terminal
            SnackbarHost(
                state.messages,
                Modifier.align(if (low) Alignment.BottomCenter else Alignment.TopCenter).windowInsetsPadding(WindowInsets.safeDrawing)
                    .padding(top = if (low) 0.dp else 44.dp, bottom = if (!low) 0.dp else if (state.atPlace) 72.dp else 64.dp),
            ) {
                Snackbar(it, shape = MaterialTheme.shapes.medium, containerColor = goatty.toast.c, contentColor = goatty.text.c, actionColor = goatty.accentText.c)
            }
        }
        Questions(core)
    }
}

private const val TERMINAL = "terminal"
private const val PLACE = "place"

/** The way to the places everything starts from. */
@Composable
fun Places(current: Screen, onGo: (Screen) -> Unit = {}) {
    ShortNavigationBar(containerColor = goatty.sidebar.c) {
        for (place in PLACES) {
            val (label, icon) = when (place) {
                Screen.Home -> "Home" to R.drawable.ic_house
                Screen.Hosts -> "Hosts" to R.drawable.ic_server
                else -> "Settings" to R.drawable.ic_sliders
            }
            ShortNavigationBarItem(
                place == current, { onGo(place) },
                icon = { Icon(painterResource(icon), null, Modifier.size(22.dp)) },
                label = { Text(label, style = MaterialTheme.typography.labelMedium) },
                colors = ShortNavigationBarItemDefaults.colors(
                    selectedIconColor = goatty.accentText.c, selectedTextColorTopIconPosition = goatty.text.c, selectedIndicatorColor = goatty.accentSoft.c,
                    unselectedIconColor = goatty.muted.c, unselectedTextColor = goatty.muted.c,
                ),
            )
        }
    }
}

private val Screen.key get() = if (this is Screen.Terminal) TERMINAL else toString()

@Composable
private fun Show(state: AppState, screen: Screen) = when (screen) {
    Screen.Home -> HomeScreen(state)
    Screen.Hosts -> HostsScreen(state)
    is Screen.EditHost -> EditHostScreen(state, screen.id)
    is Screen.Host -> HostScreen(state, screen.id)
    is Screen.Terminal -> TerminalScreen(state, screen.pane)
    is Screen.Output -> OutputScreen(state, screen.pane, screen.last, screen.find)
    Screen.Keys -> KeysScreen(state)
    is Screen.Key -> KeyScreen(state, screen.id)
    Screen.Settings -> SettingsScreen(state)
    is Screen.SettingsOf -> SettingsOfScreen(state, screen.page)
    Screen.Themes -> ThemesScreen(state)
    Screen.Fonts -> FontsScreen(state)
    Screen.KeyBar -> KeyBarScreen(state)
    Screen.About -> AboutScreen(state)
}

/** Something a program in a terminal did. */
private suspend fun AppState.happened(context: Context, pane: ULong, event: PaneEvent, buzz: () -> Unit) {
    val shown = (top as? Screen.Terminal)?.pane == pane
    val title = core.panes.value.find { it.id == pane }?.title.orEmpty()
    when (event) {
        PaneEvent.Bell -> if (shown) buzz()
        is PaneEvent.Copy -> {
            context.copy(event.text)
            if (event.notify) say(if (shown) "A program copied ${event.text.length} characters" else "$title copied ${event.text.length} characters")
        }
        PaneEvent.CopyDenied -> say("A program tried to use the clipboard. The settings don't allow it.")
        is PaneEvent.Notification -> say(listOf(event.title, event.body).filter { it.isNotBlank() }.joinToString(": ").take(300))
        is PaneEvent.CommandLine -> commandLine.emit(pane to event.text)
        PaneEvent.Watching -> {}
        // As on the desktop, a shell that ended well takes its tab along.
        is PaneEvent.Exited -> if (event.code == 0u) closePane(pane, false)
    }
}

fun Context.copy(text: String) {
    val clip = getSystemService(android.content.ClipboardManager::class.java)
    // Too much text for a message between apps throws.
    runCatching { clip.setPrimaryClip(ClipData.newPlainText("goatty", text)) }
}

/** The core didn't start: nothing works, but the reason can be reported. */
@Composable
fun Broken(why: Throwable) {
    val context = LocalContext.current
    val details = "goatty ${BuildConfig.VERSION_NAME}, Android ${android.os.Build.VERSION.RELEASE} (${android.os.Build.SUPPORTED_ABIS.joinToString()})\n" +
        why.stackTraceToString()
    MaterialTheme(darkColorScheme()) {
        Surface(Modifier.fillMaxSize()) {
            Column(Modifier.windowInsetsPadding(WindowInsets.safeDrawing).padding(24.dp), Arrangement.spacedBy(16.dp)) {
                Text("goatty couldn't start", style = MaterialTheme.typography.titleLarge)
                Text(why.message ?: why.javaClass.simpleName)
                TextButton({ context.copy(details) }) { Text("Copy details") }
            }
        }
    }
}
