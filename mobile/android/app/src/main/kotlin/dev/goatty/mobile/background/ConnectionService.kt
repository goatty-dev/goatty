package dev.goatty.mobile.background

import android.app.AlarmManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.ServiceCompat
import dev.goatty.mobile.GoattyApplication
import dev.goatty.mobile.core.HostView
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch

/**
 * Keeps the app alive while it's connected, and says so. It holds nothing
 * itself: the connections are the core's.
 */
class ConnectionService : Service() {
    private val scope: CoroutineScope = MainScope()
    private var shown = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val state = (application as GoattyApplication).state.getOrNull()
        val held = state?.core?.hosts?.value?.held().orEmpty()
        if (state == null || (held.isEmpty() && !shown)) {
            // The system wants to see the notification of whatever was started, even of what ends at once.
            show(emptyList())
            stopSelf()
            return START_NOT_STICKY
        }
        when (intent?.action) {
            DISCONNECT -> state.disconnectAll()
            REST -> state.rest()
            else -> show(held)
        }
        if (!shown) {
            shown = true
            scope.launch {
                state.core.hosts.map { it.held() }.distinctUntilChanged { a, b -> a.map { it.host.id to it.phase } == b.map { it.host.id to it.phase } }
                    .collect { if (it.isNotEmpty()) show(it) else stopSelf() }
            }
        }
        return START_NOT_STICKY
    }

    private fun show(hosts: List<HostView>) {
        val settings = (application as GoattyApplication).state.getOrNull()?.core?.settings?.value
        val type = if (Build.VERSION.SDK_INT >= 34) ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE else 0
        runCatching { ServiceCompat.startForeground(this, ID, connectionNotification(this, hosts, settings), type) }.onFailure {
            android.util.Log.w("goatty", it)
            stopSelf()
        }
    }

    override fun onDestroy() {
        scope.cancel()
        stopResting()
        NotificationManagerCompat.from(this).cancel(ID)
        super.onDestroy()
    }

    companion object {
        const val DISCONNECT = "dev.goatty.mobile.DISCONNECT"
        const val REST = "dev.goatty.mobile.REST"
        const val ID = 1
    }
}

fun Context.serviceIntent(action: String): PendingIntent =
    PendingIntent.getService(this, 0, Intent(this, ConnectionService::class.java).setAction(action), PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)

/** Let go of the connections at [time], which counts while the phone sleeps. */
fun Context.restAt(time: Long) =
    getSystemService(AlarmManager::class.java).setAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, time, serviceIntent(ConnectionService.REST))

fun Context.stopResting() = getSystemService(AlarmManager::class.java).cancel(serviceIntent(ConnectionService.REST))
