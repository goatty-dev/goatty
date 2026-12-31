package dev.goatty.mobile.ui

import android.app.Activity
import android.content.ClipData
import android.content.Context
import android.view.HapticFeedbackConstants
import androidx.activity.compose.BackHandler
import androidx.annotation.DrawableRes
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
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationRail
import androidx.compose.material3.NavigationRailItem
import androidx.compose.material3.NavigationRailItemDefaults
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
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.goatty.mobile.BuildConfig
import dev.goatty.mobile.R
import dev.goatty.mobile.core.PaneEvent
import dev.goatty.mobile.core.Reach
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.core.Shown
import dev.goatty.mobile.ui.hosts.EditHostScreen
import dev.goatty.mobile.ui.hosts.HomeScreen
import dev.goatty.mobile.ui.hosts.HostScreen
import dev.goatty.mobile.ui.hosts.HostsScreen
import dev.goatty.mobile.ui.hosts.NextStepsScreen
import dev.goatty.mobile.ui.hosts.PairedScreen
import dev.goatty.mobile.ui.hosts.Questions
import dev.goatty.mobile.ui.hosts.computers
import dev.goatty.mobile.ui.hosts.lastUsed
import dev.goatty.mobile.ui.hosts.nameOf
import dev.goatty.mobile.ui.hosts.of
import dev.goatty.mobile.ui.keys.KeyScreen
import dev.goatty.mobile.ui.keys.KeysScreen
import dev.goatty.mobile.ui.settings.AboutScreen
import dev.goatty.mobile.ui.settings.BackupScreen
import dev.goatty.mobile.ui.settings.EditThemeScreen
import dev.goatty.mobile.ui.settings.FontsScreen
import dev.goatty.mobile.ui.settings.KeyBarScreen
import dev.goatty.mobile.ui.settings.SettingsOfScreen
import dev.goatty.mobile.ui.settings.SettingsScreen
import dev.goatty.mobile.ui.settings.ThemesScreen
import dev.goatty.mobile.ui.setup.*
import dev.goatty.mobile.ui.terminal.OutputScreen
import dev.goatty.mobile.ui.terminal.TerminalScreen
import dev.goatty.mobile.ui.terminal.WorkspaceScreen
import dev.goatty.mobile.ui.ways.AddHostScreen
import dev.goatty.mobile.ui.ways.HostTailscaleScreen
import dev.goatty.mobile.ui.ways.ImportScreen
import dev.goatty.mobile.ui.ways.KnownHostsScreen
import dev.goatty.mobile.ui.ways.PairNearbyScreen
import dev.goatty.mobile.ui.ways.PairQuestion
import dev.goatty.mobile.ui.ways.PairScreen
import dev.goatty.mobile.ui.ways.ScanScreen
import dev.goatty.mobile.ui.ways.ShareHostsScreen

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
    SavedFades(state)
    LaunchedEffect(Unit) { core.told.collect { if (it.inApp) state.toast(it) } }
    LaunchedEffect(Unit) { core.over.collect { key -> state.toasts.removeAll { it.key == key } } }

    GoattyTheme(colors) {
        // Behind a lock there's nothing, not even in the dark.
        if (state.lock.locked) {
            Box(Modifier.fillMaxSize().background(goatty.bg.c)) { LockScreen(state) }
            return@GoattyTheme
        }
        LaunchedEffect(Unit) { state.start() }
        val workspace by core.workspace.collectAsStateWithLifecycle()
        val opening by core.opening.collectAsStateWithLifecycle()
        LaunchedEffect(workspace?.uid, opening == null, state.wanted) { if (opening == null && workspace != null) state.arrived() }
        // Elsewhere no terminal is on screen, and those that aren't cost less.
        val terminal = Screen.Terminal in state.stack
        LaunchedEffect(terminal) { if (!terminal) state.run({ core.app.setVisible(emptyList()) }) }

        val window = currentWindow()
        SideEffect { state.pairs = window.kind == WindowKind.EXPANDED }
        CompositionLocalProvider(LocalWindow provides window, LocalAim provides state.aim) {
            BackHandler(state.canGoBack) { state.back() }
            Screens(state, window)
            Over(state)
            state.finder?.let { FinderScreen(state, it) }
            WorkspaceDialogs(state)
            PairQuestion(state)
            Questions(core)
        }
    }
}

/** What the app is showing, and the way it changes. */
@Composable
private fun Screens(state: AppState, window: Window) {
    val saved = rememberSaveableStateHolder()
    // A screen keeps its state under others, not after it was left: opened again, it starts anew.
    val open = state.stack.map { it.toString() }
    var kept by rememberSaveable { mutableStateOf(open) }
    LaunchedEffect(open) {
        (kept - open.toSet() - Screen.Terminal.toString() - PLACES.map { it.toString() }.toSet()).forEach(saved::removeState)
        kept = open
    }
    @Composable
    fun One(screen: Screen) = saved.SaveableStateProvider(screen.toString()) { Show(state, screen) }

    // The places are beside everything but a terminal, or below them on a phone.
    val rail = window.kind != WindowKind.COMPACT
    val shown = Shown(state.top, state.atPlace, if (window.kind == WindowKind.EXPANDED) state.listAt else -1, state.stack.getOrNull(state.listAt), state.stack.first())
    Box(Modifier.fillMaxSize().background(goatty.bg.c)) {
        AnimatedContent(
            shown, Modifier.fillMaxSize(),
            transitionSpec = {
                val side = if (state.backwards) -1 else 1
                (fadeIn(tween(180)) + slideInHorizontally(tween(220)) { side * it / 12 }) togetherWith
                    (fadeOut(tween(120)) + slideOutHorizontally(tween(220)) { -side * it / 12 })
            },
            // The navigation stays where it is.
            contentKey = { if (rail && !it.screen.alone) RAIL else if (it.place) PLACE else it.screen.toString() },
            label = "screen",
        ) { now ->
            when {
                rail && !now.screen.alone -> Row {
                    Rail(now.first, waits(state), state::goTo)
                    AnimatedContent(
                        now, Modifier.weight(1f).consumeWindowInsets(WindowInsets.safeDrawing.only(WindowInsetsSides.Start)),
                        transitionSpec = { fadeIn(tween(160)) togetherWith fadeOut(tween(90)) }, contentKey = { if (it.listAt >= 0) "list ${it.list}" else it.screen.toString() }, label = "page",
                    ) { at ->
                        if (at.listAt >= 0 && at.list != null) {
                            SideBySide(window, { One(at.list) }, {
                                // The first page beside a list has nowhere to go back to.
                                val page = if (at.screen == at.list) state.beside(at.list) else at.screen
                                val first = at.screen == at.list || state.stack.getOrNull(at.listAt + 1) == at.screen
                                if (page != null) AnimatedContent(page, transitionSpec = { fadeIn(tween(140)) togetherWith fadeOut(tween(80)) }, contentKey = { it.toString() }, label = "detail") { p ->
                                    CompositionLocalProvider(LocalBeside provides first) { One(p) }
                                }
                            })
                        } else {
                            One(at.screen)
                        }
                    }
                }
                now.place -> Column {
                    AnimatedContent(
                        now.screen, Modifier.weight(1f).consumeWindowInsets(WindowInsets.navigationBars),
                        transitionSpec = { fadeIn(tween(160)) togetherWith fadeOut(tween(90)) }, contentKey = { it.toString() }, label = "place",
                    ) { One(it) }
                    Places(now.screen, waits(state), state::goTo)
                }
                else -> One(now.screen)
            }
        }
    }
}

private data class Shown(val screen: Screen, val place: Boolean, val listAt: Int, val list: Screen?, val first: Screen)

/** Needs the whole window. */
private val Screen.alone get() = this == Screen.Terminal || this is Screen.Output

/** What's next to a list before something in it was picked. */
private fun AppState.beside(list: Screen?): Screen? = when (list) {
    Screen.Settings -> Screen.SettingsOf(dev.goatty.mobile.ui.settings.SettingsPage.APPEARANCE)
    Screen.Hosts -> core.hosts.value.let { all -> all.computers().maxByOrNull(all::lastUsed) }?.let { Screen.Host(it.host.id) }
    else -> null
}

/** A list and its page. The gap between them is the fold's, if there is one. */
@Composable
private fun SideBySide(window: Window, list: @Composable () -> Unit, page: @Composable () -> Unit) {
    val density = LocalDensity.current
    val fold = window.hinge?.takeIf { it.upright }
    Row(Modifier.fillMaxSize()) {
        val width = fold?.let { with(density) { it.bounds.left.toDp() } - RAIL_WIDTH }?.takeIf { it > 240.dp } ?: 360.dp
        Box(Modifier.width(width).fillMaxHeight().consumeWindowInsets(WindowInsets.safeDrawing.only(WindowInsetsSides.End))) { list() }
        Box(Modifier.width(fold?.let { with(density) { it.bounds.width.toDp() } }?.coerceAtLeast(1.dp) ?: 1.dp).fillMaxHeight().background(goatty.divider.c))
        Box(Modifier.weight(1f).fillMaxHeight()) { page() }
    }
}

/** Messages, over everything. */
@Composable
private fun Over(state: AppState) {
    val hosts by state.core.hosts.collectAsStateWithLifecycle()
    Box(Modifier.fillMaxSize()) {
        // Over a terminal, the bottom is where one types.
        val low = state.top != Screen.Terminal
        Toasts(
            state.toasts, hosts, Modifier.align(Alignment.TopCenter).windowInsetsPadding(WindowInsets.safeDrawing).padding(top = if (low) 0.dp else 44.dp),
            onOpen = state::follow, onDismiss = { state.toasts.remove(it) },
        )
        SnackbarHost(
            state.messages,
            Modifier.align(if (low) Alignment.BottomCenter else Alignment.TopCenter).windowInsetsPadding(WindowInsets.safeDrawing).widthIn(max = 560.dp)
                .padding(top = if (low) 0.dp else 44.dp, bottom = if (!low) 0.dp else if (state.atPlace) 72.dp else 64.dp),
        ) {
            Snackbar(it, shape = MaterialTheme.shapes.medium, containerColor = goatty.toast.c, contentColor = goatty.text.c, actionColor = goatty.accentText.c)
        }
    }
}

private const val PLACE = "place"
private const val RAIL = "rail"
private val RAIL_WIDTH = 80.dp

private fun Screen.sign(): Pair<String, Int> = when (this) {
    Screen.Home -> "Home" to R.drawable.ic_house
    Screen.Hosts -> "Hosts" to R.drawable.ic_server
    else -> "Settings" to R.drawable.ic_sliders
}

/** Whether something in the settings waits for the user: only the Sync page has such things. */
@Composable
fun waits(state: AppState): Boolean {
    val sync by state.core.sync.collectAsStateWithLifecycle()
    return remember(sync) { sync.news()?.second == true }
}

@Composable
private fun Sign(@DrawableRes icon: Int, waiting: Boolean) = BadgedBox({ if (waiting) Badge(Modifier.semantics { contentDescription = "Something waits for you" }, containerColor = goatty.warning.c) }) {
    Icon(painterResource(icon), null, Modifier.size(22.dp))
}

/** [Places] at the side, for windows that are wide or low. */
@Composable
fun Rail(current: Screen, waiting: Boolean = false, onGo: (Screen) -> Unit = {}) {
    NavigationRail(
        Modifier.fillMaxHeight(), containerColor = goatty.sidebar.c, windowInsets = WindowInsets.safeDrawing.only(WindowInsetsSides.Start + WindowInsetsSides.Vertical),
    ) {
        Spacer(Modifier.weight(1f))
        for (place in PLACES) {
            val (label, icon) = place.sign()
            NavigationRailItem(
                place == current, { onGo(place) },
                icon = { Sign(icon, waiting && place == Screen.Settings) },
                label = { Text(label, style = MaterialTheme.typography.labelMedium) },
                colors = NavigationRailItemDefaults.colors(
                    selectedIconColor = goatty.accentText.c, selectedTextColor = goatty.text.c, indicatorColor = goatty.accentSoft.c,
                    unselectedIconColor = goatty.muted.c, unselectedTextColor = goatty.muted.c,
                ),
            )
        }
        Spacer(Modifier.weight(1f))
    }
}

/** The way to the places everything starts from. */
@Composable
fun Places(current: Screen, waiting: Boolean = false, onGo: (Screen) -> Unit = {}) {
    ShortNavigationBar(containerColor = goatty.sidebar.c) {
        for (place in PLACES) {
            val (label, icon) = place.sign()
            ShortNavigationBarItem(
                place == current, { onGo(place) },
                icon = { Sign(icon, waiting && place == Screen.Settings) },
                label = { Text(label, style = MaterialTheme.typography.labelMedium) },
                colors = ShortNavigationBarItemDefaults.colors(
                    selectedIconColor = goatty.accentText.c, selectedTextColorTopIconPosition = goatty.text.c, selectedIndicatorColor = goatty.accentSoft.c,
                    unselectedIconColor = goatty.muted.c, unselectedTextColor = goatty.muted.c,
                ),
            )
        }
    }
}

/** Its editors say which hosts get what's saved. */
@Composable
private fun SaveFor(state: AppState, content: @Composable () -> Unit) {
    val hosts by state.core.hosts.collectAsStateWithLifecycle()
    val setups by state.core.setups.collectAsStateWithLifecycle()
    val host = hosts.of(state.setupHost)?.host
    val reach = host?.let { setups[it.id]?.reach }
    CompositionLocalProvider(LocalSaveFor provides reach?.words(hosts.nameOf(host))?.let { it to if (reach is Reach.All) "all" else "1 host" }, content)
}

@Composable
private fun Show(state: AppState, screen: Screen) = when (screen) {
    Screen.Home -> HomeScreen(state)
    Screen.Hosts -> HostsScreen(state)
    is Screen.EditHost -> EditHostScreen(state, screen.id)
    Screen.AddHost -> AddHostScreen(state)
    Screen.Scan -> ScanScreen(state)
    is Screen.Pair -> PairScreen(state, screen.address)
    is Screen.PairNearby -> PairNearbyScreen(state, screen.computer)
    is Screen.NextSteps -> NextStepsScreen(state, screen.id, screen.fresh)
    is Screen.Paired -> PairedScreen(state, screen.ids, screen.problems)
    Screen.ShareHosts -> ShareHostsScreen(state)
    Screen.Import -> ImportScreen(state)
    is Screen.HostTailscale -> HostTailscaleScreen(state, screen.id)
    Screen.KnownHosts -> KnownHostsScreen(state)
    is Screen.Host -> HostScreen(state, screen.id)
    Screen.Workspace -> WorkspaceScreen(state)
    Screen.Terminal -> TerminalScreen(state)
    Screen.Notices -> NoticesScreen(state)
    is Screen.Output -> OutputScreen(state, screen.pane, screen.last, screen.find)
    Screen.Keys -> KeysScreen(state)
    is Screen.Key -> KeyScreen(state, screen.id)
    Screen.Settings -> SettingsScreen(state)
    is Screen.SettingsOf -> SettingsOfScreen(state, screen.page)
    Screen.Themes -> ThemesScreen(state)
    Screen.Fonts -> FontsScreen(state)
    Screen.KeyBar -> KeyBarScreen(state)
    Screen.About -> AboutScreen(state)
    is Screen.EditTheme -> EditThemeScreen(state, screen.id)
    Screen.Backup -> BackupScreen(state)
    Screen.Sync -> SyncScreen(state)
    is Screen.SyncHost -> SyncHostScreen(state, screen.device)
    is Screen.TrustDevice -> TrustDeviceScreen(state, screen.device)
    Screen.Shortcuts -> ShortcutsScreen(state)
    is Screen.Shortcut -> ShortcutScreen(state, screen.action)
    is Screen.ShellOf -> ShellScreen(state, screen.page)
    Screen.AgentHooks -> AgentHooksScreen(state)
    Screen.Prompt -> PromptScreen(state)
    Screen.PromptParts -> PromptPartsScreen(state)
    Screen.Folders -> FoldersScreen(state)
    Screen.Health -> HealthScreen(state)
    Screen.Versions -> VersionsScreen(state)
    Screen.Plugins -> PluginsScreen(state)
    is Screen.Plugin -> PluginScreen(state, screen.id)
    is Screen.InstallPlugin -> InstallPluginScreen(state, screen.id)
    Screen.Snippets -> SnippetsScreen(state)
    is Screen.EditSnippet -> SaveFor(state) { EditSnippetScreen(state, screen.plugin, screen.id, screen.line) }
    Screen.Aliases -> AliasesScreen(state)
    is Screen.EditAlias -> SaveFor(state) { EditAliasScreen(state, screen.suffix, screen.name) }
    Screen.FoundAliases -> FoundAliasesScreen(state)
    Screen.Expansions -> ExpansionsScreen(state)
    is Screen.EditExpansion -> SaveFor(state) { EditExpansionScreen(state, screen.plugin, screen.id) }
    Screen.Commands -> CommandsScreen(state)
    is Screen.EditCommand -> EditCommandScreen(state, screen.action)
}

/** Something a program in a terminal did. */
private suspend fun AppState.happened(context: Context, pane: ULong, event: PaneEvent, buzz: () -> Unit) {
    val shown = top == Screen.Terminal && terminal?.surfaces.orEmpty().any { it.pane == pane && it.view != null }
    val title = core.panes.value.find { it.id == pane }?.label() ?: "A program"
    when (event) {
        PaneEvent.Bell -> if (shown) buzz()
        is PaneEvent.Copy -> {
            context.copy(event.text)
            if (event.notify) say(if (shown) "A program copied ${event.text.length} characters" else "$title copied ${event.text.length} characters")
        }
        PaneEvent.CopyDenied -> say("A program tried to use the clipboard. The settings don't allow it.")
        is PaneEvent.CommandLine -> commandLine.emit(pane to event.text)
        PaneEvent.Watching -> {}
        // The core takes it out of its tab.
        is PaneEvent.Exited -> {}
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
