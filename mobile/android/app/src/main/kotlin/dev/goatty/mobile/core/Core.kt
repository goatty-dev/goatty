package dev.goatty.mobile.core

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.os.Build
import android.provider.Settings.Global
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.ConcurrentHashMap

/**
 * The shared core and its state as flows. The core says what changed; the
 * values are read again in the background.
 */
class Core(context: Context) : Platform {
    private val vault = Vault(File(context.noBackupFilesDir, "vault"))
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val topics = Topic.entries.associateWith { Channel<Unit>(Channel.CONFLATED) }
    private val views = ConcurrentHashMap<ULong, () -> Unit>()

    init {
        Native.startLog(context.applicationInfo.flags and android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE != 0)
        check(Native.layoutVersion() == Native.LAYOUT) { "The app and its core don't fit together. Install the app again." }
    }

    val dir = File(context.filesDir, "core")
    val app = App(AppConfig(dir.path, deviceName(context)), this)

    private val hostsState = MutableStateFlow(app.hosts())
    private val panesState = MutableStateFlow(app.panes())
    private val questionsState = MutableStateFlow(app.questions())
    private val keysState = MutableStateFlow(app.keys())
    private val settingsState = MutableStateFlow(app.settings())
    private val colorsState = MutableStateFlow(app.colors())
    private val layoutState = MutableStateFlow(app.keyLayout())
    private val modifiersState = MutableStateFlow(app.modifiers())

    val hosts: StateFlow<List<HostView>> = hostsState
    val panes: StateFlow<List<PaneView>> = panesState
    val questions: StateFlow<List<Question>> = questionsState
    val keys: StateFlow<List<SshKey>> = keysState
    val settings: StateFlow<Settings> = settingsState
    val colors: StateFlow<UiColors> = colorsState
    val keyLayout: StateFlow<KeyLayout> = layoutState
    val modifiers: StateFlow<ModifierStates> = modifiersState

    /** Bells, clipboard writes and the like, with the pane they're from. */
    val events = MutableSharedFlow<Pair<ULong, PaneEvent>>(extraBufferCapacity = 64, onBufferOverflow = BufferOverflow.DROP_OLDEST)

    /** Whether the app is in front, in the order it happened. */
    val foreground = Channel<Boolean>(Channel.CONFLATED)

    init {
        scope.launch { for (on in foreground) app.setForeground(on) }
        for ((topic, channel) in topics) scope.launch { for (x in channel) read(topic) }
        watchNetwork(context)
    }

    private fun read(topic: Topic) {
        when (topic) {
            Topic.HOSTS -> hostsState.value = app.hosts()
            Topic.PANES -> {
                panesState.value = app.panes()
                hostsState.value = app.hosts()
            }
            Topic.QUESTIONS -> questionsState.value = app.questions()
            Topic.KEYS -> keysState.value = app.keys()
            Topic.SETTINGS -> {
                settingsState.value = app.settings()
                colorsState.value = app.colors()
                layoutState.value = app.keyLayout()
            }
            Topic.MODIFIERS -> modifiersState.value = app.modifiers()
        }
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

    // ---- the network ----

    private fun watchNetwork(context: Context) {
        val manager = context.getSystemService(ConnectivityManager::class.java)
        manager.registerDefaultNetworkCallback(object : ConnectivityManager.NetworkCallback() {
            private var current: Network? = null
            private var lost = false

            override fun onAvailable(network: Network) {
                val moved = lost || (current != null && current != network)
                current = network
                lost = false
                if (moved) scope.launch { app.networkChanged() }
            }

            override fun onLost(network: Network) {
                lost = true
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

    override fun secretGet(name: String, interactive: Boolean) = guard { vault.get(name) }

    override fun secretPut(name: String, value: ByteArray) = guard { vault.put(name, value) }

    override fun secretDelete(name: String) = vault.delete(name)

    override fun createKey(id: String) = guard { vault.createKey(id) }

    override fun deleteKey(id: String) = vault.deleteKey(id)

    override fun sign(id: String, data: ByteArray) = guard { vault.sign(id, data) }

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
