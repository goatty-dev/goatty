package dev.goatty.mobile.background

import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Build
import android.os.PowerManager
import android.os.SystemClock
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.KeepAlive
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.ProgramState
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.core.WorkspaceView
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.hosts.DEMO
import dev.goatty.mobile.ui.hosts.KILLED
import dev.goatty.mobile.ui.hosts.KILLED_OVER
import dev.goatty.mobile.ui.hosts.computers
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch

/** Hosts whose connection is worth staying alive for. The demo is inside the app. */
fun List<HostView>.held() = computers().filter { it.host.id != DEMO && (it.phase == Phase.Connected || it.phase is Phase.Reconnecting) }

/** How long to stay connected, in milliseconds. Null: until the user disconnects. */
fun KeepAlive.time(): Long? = when (this) {
    KeepAlive.QUARTER_HOUR -> 15 * 60_000L
    KeepAlive.HOUR -> 60 * 60_000L
    KeepAlive.FOUR_HOURS -> 4 * 60 * 60_000L
    KeepAlive.ALWAYS -> null
}

/** An agent does something whose end the user wants to hear about. */
fun WorkspaceView?.works() = this != null && (tabs + detached).any { t -> t.panes.any { it.report?.state == ProgramState.WORKING } }

/**
 * What happens while nobody looks: the service that keeps the connections, how
 * long it may, and what the phone tells the user meanwhile.
 */
class Background(private val context: Context, private val state: AppState) {
    private val core = state.core
    private val notifications = Notifications(context, core)
    private val lock = context.getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "goatty:agent").apply { setReferenceCounted(false) }
    private var inFront = false

    init {
        lookBack()
        state.scope.launch {
            core.hosts.map { it.held().isNotEmpty() }.distinctUntilChanged().collect { held ->
                if (held) begin() else context.stopService(service())
                remember()
            }
        }
        state.scope.launch { core.told.collect { if (it.system) notifications.show(it, core.hosts.value, core.settings.value) } }
        state.scope.launch { core.over.collect(notifications::remove) }
        // The phone may sleep in between, except while an agent works: its end would come too late.
        state.scope.launch {
            combine(core.workspace, core.inFront, core.hosts) { ws, front, hosts -> !front && ws.works() && hosts.held().isNotEmpty() }.distinctUntilChanged().collect(::stayAwake)
        }
    }

    /** What was told in full when nobody else could see it is reworded on a locked phone, and back. */
    private val screen = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            val hosts = core.hosts.value
            val present = intent.action == Intent.ACTION_USER_PRESENT
            notifications.retell(hosts, core.settings.value, present)
            val manager = NotificationManagerCompat.from(context)
            if (manager.activeNotifications.none { it.id == ConnectionService.ID }) return
            try {
                manager.notify(ConnectionService.ID, connectionNotification(context, hosts.held(), core.settings.value, present))
            } catch (e: SecurityException) {
                android.util.Log.w("goatty", e)
            }
        }
    }

    init {
        val moments = IntentFilter(Intent.ACTION_SCREEN_OFF).apply {
            addAction(Intent.ACTION_SCREEN_ON)
            addAction(Intent.ACTION_USER_PRESENT)
        }
        // Exported, because unlocking is told by the System UI, which counts as another app. Nobody else may send these.
        ContextCompat.registerReceiver(context, screen, moments, ContextCompat.RECEIVER_EXPORTED)
    }

    private fun service() = Intent(context, ConnectionService::class.java)

    private fun begin() {
        // Only an app in front may. In the background it stays as it is, until the user is back.
        if (inFront) runCatching { ContextCompat.startForegroundService(context, service()) }.onFailure { android.util.Log.w("goatty", it) }
    }

    /** Notifications are welcome from now on: the service's own was dropped before. */
    fun allowed() {
        if (core.hosts.value.held().isNotEmpty()) begin()
    }

    fun entered(settings: Settings) {
        inFront = true
        context.stopResting()
        state.returned(settings)
        core.toFront(true)
        allowed()
        remember()
    }

    fun left(settings: Settings) {
        inFront = false
        core.toFront(false)
        if (core.hosts.value.held().isNotEmpty()) settings.keepAlive.time()?.let { context.restAt(SystemClock.elapsedRealtime() + it) }
        remember()
    }

    private fun stayAwake(on: Boolean) {
        // Not for longer than the connection is kept anyway.
        if (on) lock.acquire(core.settings.value.keepAlive.time() ?: MOST_AWAKE) else if (lock.isHeld) lock.release()
    }

    // ---- phones that stop apps ----

    /** Leave a note for the next start: whether the app was needed when it ended. */
    private fun remember() {
        if (Build.VERSION.SDK_INT < 30) return
        val needed = !inFront && core.hosts.value.held().isNotEmpty()
        runCatching { context.getSystemService(ActivityManager::class.java).setProcessStateSummary(byteArrayOf(if (needed) 1 else 0)) }
    }

    private fun lookBack() {
        if (Build.VERSION.SDK_INT < 30 || core.prefs.getBoolean(KILLED_OVER, false)) return
        val last = runCatching { context.getSystemService(ActivityManager::class.java).getHistoricalProcessExitReasons(null, 0, 1).firstOrNull() }.getOrNull() ?: return
        if (last.timestamp <= core.prefs.getLong(LOOKED_AT, 0)) return
        core.prefs.edit().putLong(LOOKED_AT, last.timestamp).apply()
        val needed = last.processStateSummary?.firstOrNull() == 1.toByte()
        if (needed && last.reason in VENDORS) core.prefs.edit().putBoolean(KILLED, true).apply()
    }

    private companion object {
        const val LOOKED_AT = "exit_looked_at"
        const val MOST_AWAKE = 8 * 60 * 60_000L

        /** How it looks when a phone's own battery saving did it, and neither the user, a crash nor a lack of memory. */
        val VENDORS = if (Build.VERSION.SDK_INT < 30) emptySet() else setOf(
            ApplicationExitInfo.REASON_UNKNOWN, ApplicationExitInfo.REASON_SIGNALED, ApplicationExitInfo.REASON_OTHER, ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE,
        )
    }
}
