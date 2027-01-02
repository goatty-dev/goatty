package dev.goatty.mobile.core

import android.content.Context
import android.content.SharedPreferences
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.Build
import android.provider.Settings.Global
import dev.goatty.mobile.BuildConfig
import dev.goatty.mobile.ui.hosts.DEMO
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch

/**
 * The shared core and its state as flows. The core says what changed; the
 * values are read again in the background.
 */
class Core(val context: Context) : Platform {
    val vault = Vault(File(context.noBackupFilesDir, "vault"))
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val topics = Topic.entries.associateWith { Channel<Unit>(Channel.CONFLATED) }
    private val views = ConcurrentHashMap<ULong, () -> Unit>()

    init {
        Native.startLog(context.applicationInfo.flags and android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE != 0)
        check(Native.layoutVersion() == Native.LAYOUT) { "The app and its core don't fit together. Install the app again." }
    }

    /** What only this app has to remember, and no setting. */
    val prefs: SharedPreferences = context.getSharedPreferences("app", Context.MODE_PRIVATE)

    val dir = File(context.filesDir, "core")
    val app = App(AppConfig(dir.path, deviceName(context)), this).also {
        // Earlier builds offered the demo, and it may still be among the hosts.
        if (!BuildConfig.DEBUG) runCatching { it.forgetHost(DEMO) }
    }

    private val hostsState = MutableStateFlow(app.hosts())
    private val panesState = MutableStateFlow(app.panes())
    private val questionsState = MutableStateFlow(app.questions())
    private val keysState = MutableStateFlow(app.keys())
    private val settingsState = MutableStateFlow(app.settings())
    private val colorsState = MutableStateFlow(app.colors())
    private val layoutState = MutableStateFlow(app.keyLayout())
    private val modifiersState = MutableStateFlow(app.modifiers())
    private val workspaceState = MutableStateFlow(app.workspace())
    private val openingState = MutableStateFlow(app.opening())
    private val startState = MutableStateFlow(app.startView())
    private val noticesState = MutableStateFlow(app.recentNotices())
    private val setupsState = MutableStateFlow<Map<String, HostSetup>>(emptyMap())
    private val syncState = MutableStateFlow(SyncView(false, false, emptyList(), emptyList(), emptyList(), emptyList(), emptyList()))

    val hosts: StateFlow<List<HostView>> = hostsState
    val panes: StateFlow<List<PaneView>> = panesState
    val questions: StateFlow<List<Question>> = questionsState
    val keys: StateFlow<List<SshKey>> = keysState
    val settings: StateFlow<Settings> = settingsState
    val colors: StateFlow<UiColors> = colorsState
    val keyLayout: StateFlow<KeyLayout> = layoutState
    val modifiers: StateFlow<ModifierStates> = modifiersState

    /** The open workspace. */
    val workspace: StateFlow<WorkspaceView?> = workspaceState

    /** Where the app is on its way to. */
    val opening: StateFlow<Opening?> = openingState

    /** What the start screen shows. Only kept up to date while somebody looks. */
    val start: StateFlow<StartView> = startState
    val notices: StateFlow<List<Notice>> = noticesState

    /** How the shells of a host are set up, for those somebody asked about. */
    val setups: StateFlow<Map<String, HostSetup>> = setupsState

    /** The settings that hosts share. Only kept up to date while somebody looks. */
    val sync: StateFlow<SyncView> = syncState

    private val networkState = MutableStateFlow<NetworkState?>(null)

    /** Null: the phone hasn't said anything yet. */
    val network: StateFlow<NetworkState?> = networkState

    /** Something to tell the user now. */
    val told = MutableSharedFlow<Notice>(extraBufferCapacity = 16, onBufferOverflow = BufferOverflow.DROP_OLDEST)

    /** The key of a notice that has been seen or answered. */
    val over = MutableSharedFlow<String>(extraBufferCapacity = 32, onBufferOverflow = BufferOverflow.DROP_OLDEST)

    /** Bells, clipboard writes and the like, with the pane they're from. */
    val events = MutableSharedFlow<Pair<ULong, PaneEvent>>(extraBufferCapacity = 64, onBufferOverflow = BufferOverflow.DROP_OLDEST)

    private val frontState = MutableStateFlow(false)

    /** Whether the app is in front. */
    val inFront: StateFlow<Boolean> = frontState

    /** What the core still has to hear of it, in the order it happened. */
    private val foreground = Channel<Boolean>(Channel.CONFLATED)

    fun toFront(on: Boolean) {
        frontState.value = on
        foreground.trySend(on)
    }

    private val showing = Channel<List<Shown>>(Channel.CONFLATED)

    init {
        scope.launch { for (on in foreground) app.setForeground(on) }
        scope.launch { for (panes in showing) app.setVisible(panes) }
        for ((topic, channel) in topics) scope.launch { for (x in channel) read(topic) }
        // What happened while nobody looked.
        scope.launch { startState.subscriptionCount.map { it > 0 }.distinctUntilChanged().collect { if (it) read(Topic.WORKSPACES) } }
        scope.launch { syncState.subscriptionCount.map { it > 0 }.distinctUntilChanged().collect { if (it) readSync() } }
        watchNetwork(context)
        // Another network is another chance.
        scope.launch {
            combine(frontState, hostsState, networkState) { front, hosts, network -> (front && hosts.any { it.isLost }) to network }
                .distinctUntilChanged().collectLatest { (lost, _) -> if (lost) findLost() }
        }
    }

    // One at a time: what was read first must not replace what was read last.
    @Synchronized
    private fun read(topic: Topic) {
        when (topic) {
            Topic.HOSTS -> {
                hostsState.value = app.hosts()
                readSync()
                readWorkspaces()
            }
            Topic.PANES -> {
                panesState.value = app.panes()
                hostsState.value = app.hosts()
                readWorkspaces()
            }
            Topic.WORKSPACES -> {
                noticesState.value = app.recentNotices()
                readWorkspaces()
            }
            Topic.QUESTIONS -> questionsState.value = app.questions()
            Topic.KEYS -> keysState.value = app.keys()
            Topic.SETTINGS -> {
                settingsState.value = app.settings()
                colorsState.value = app.colors()
                layoutState.value = app.keyLayout()
            }
            Topic.MODIFIERS -> modifiersState.value = app.modifiers()
            Topic.SETUP -> {
                setupsState.value = app.setups().associateBy { it.hostId }
                readSync()
            }
        }
    }

    @Synchronized
    private fun readSync() {
        if (syncState.subscriptionCount.value > 0) syncState.value = app.sync()
    }

    private fun readWorkspaces() {
        // In this order: whoever sees that it's over finds the workspace there.
        workspaceState.value = app.workspace()
        openingState.value = app.opening()
        if (startState.subscriptionCount.value > 0) startState.value = app.startView()
    }

    /** Read [topic] now, for something the user just did. */
    fun reread(topic: Topic) = read(topic)

    fun change(change: (Settings) -> Settings) {
        app.setSettings(change(app.settings()))
        read(Topic.SETTINGS)
    }

    /** [onDirty] is called on the core's threads. */
    fun watchPane(pane: ULong, onDirty: () -> Unit) {
        views[pane] = onDirty
    }

    fun unwatchPane(pane: ULong, onDirty: () -> Unit) {
        views.remove(pane, onDirty)
    }

    /**
     * The panes on screen, the only ones that are sent all of their output.
     * One after the other: an older list must not replace a newer one.
     */
    fun showPanes(panes: List<Shown>) {
        showing.trySend(panes)
    }

    // ---- the network ----

    private fun watchNetwork(context: Context) {
        val states = Channel<Pair<NetworkState, Boolean>>(Channel.UNLIMITED)
        scope.launch {
            for ((state, switched) in states) {
                app.setNetwork(state, switched)
                networkState.value = state
            }
        }
        val manager = context.getSystemService(ConnectivityManager::class.java)
        manager.registerDefaultNetworkCallback(object : ConnectivityManager.NetworkCallback() {
            private var current: Network? = null
            private var known: NetworkState? = null
            private var moved = false

            override fun onAvailable(network: Network) {
                moved = moved || known?.online == false || (current != null && current != network)
                current = network
            }

            /** Always comes right after [onAvailable], and again when it changes. */
            override fun onCapabilitiesChanged(network: Network, can: NetworkCapabilities) {
                val now = NetworkState(true, !can.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED), can.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR))
                if (now == known && !moved) return
                known = now
                states.trySend(now to moved)
                moved = false
            }

            override fun onLost(network: Network) {
                val now = (known ?: NetworkState(false, false, false)).copy(online = false)
                known = now
                states.trySend(now to false)
            }
        })
    }

    // ---- Platform: called from the core's threads ----

    override fun changed(topic: Topic) {
        topics.getValue(topic).trySend(Unit)
    }

    override fun paneDirty(pane: ULong) {
        views[pane]?.invoke()
    }

    override fun paneEvent(pane: ULong, event: PaneEvent) {
        events.tryEmit(pane to event)
    }

    override fun notice(notice: Notice) {
        told.tryEmit(notice)
    }

    override fun noticeOver(key: String) {
        over.tryEmit(key)
    }

    override fun secretGet(name: String, interactive: Boolean) = guard { vault.get(name) }

    override fun secretPut(name: String, value: ByteArray) = guard { vault.put(name, value) }

    override fun secretDelete(name: String) = vault.delete(name)

    override fun createKey(id: String) = guard { vault.createKey(id) }

    override fun deleteKey(id: String) = vault.deleteKey(id)

    override fun sign(id: String, data: ByteArray) = guard { vault.sign(id, data) }

    override fun tailnetWay(address: String) = context.tailnetWay(address)

    override fun lanWay(address: String) = context.lanWay(address)

    override fun download(url: String, path: String, progress: Progress) = guard {
        val connection = URL(url).openConnection() as HttpURLConnection
        connection.connectTimeout = 15_000
        connection.readTimeout = 30_000
        try {
            check(connection.responseCode == 200) { "The server answered ${connection.responseCode}." }
            val total = connection.contentLengthLong.coerceAtLeast(0)
            var done = 0L
            connection.inputStream.use { from ->
                File(path).outputStream().use { to ->
                    val buffer = ByteArray(64 * 1024)
                    while (true) {
                        val n = from.read(buffer)
                        if (n < 0) break
                        to.write(buffer, 0, n)
                        done += n
                        if (!progress.report(done.toULong(), total.toULong())) throw PlatformException.Cancelled()
                    }
                }
            }
        } finally {
            connection.disconnect()
        }
    }

    private inline fun <T> guard(f: () -> T): T = try {
        f()
    } catch (e: PlatformException) {
        throw e
    } catch (e: Exception) {
        android.util.Log.w("goatty", e)
        throw PlatformException.Failed(e.message ?: e.javaClass.simpleName)
    }

    private companion object {
        fun deviceName(context: Context): String =
            Global.getString(context.contentResolver, Global.DEVICE_NAME)?.takeIf { it.isNotBlank() } ?: Build.MODEL ?: "Android"
    }
}
