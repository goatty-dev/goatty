package dev.goatty.mobile.background

import android.Manifest
import android.app.KeyguardManager
import android.app.Notification
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import androidx.core.app.NotificationChannelCompat
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import dev.goatty.mobile.MainActivity
import dev.goatty.mobile.R
import dev.goatty.mobile.core.Core
import dev.goatty.mobile.core.HostView
import dev.goatty.mobile.core.Notice
import dev.goatty.mobile.core.NoticeKind
import dev.goatty.mobile.core.Phase
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.ui.cleanName
import dev.goatty.mobile.ui.cleanText
import dev.goatty.mobile.ui.hosts.nameOf
import dev.goatty.mobile.ui.hosts.of
import java.util.UUID

/** The kinds the user can silence in the phone's settings, one by one. */
private enum class Kind(val id: String, val title: String, val about: String, val importance: Int) {
    WAITING("waiting", "Agents that need you", "Questions and permissions", NotificationManagerCompat.IMPORTANCE_HIGH),
    DONE("done", "Agents that are done", "Finished, or failed", NotificationManagerCompat.IMPORTANCE_DEFAULT),
    PROGRAMS("programs", "Programs", "What programs in a terminal send", NotificationManagerCompat.IMPORTANCE_DEFAULT),
    CONNECTION("connection", "Connection", "Shown while goatty stays connected", NotificationManagerCompat.IMPORTANCE_LOW),
}

private fun NoticeKind.kind() = when (this) {
    NoticeKind.WAITING -> Kind.WAITING
    NoticeKind.DONE, NoticeKind.FAILED -> Kind.DONE
    NoticeKind.PROGRAM -> Kind.PROGRAMS
}

/** What a locked phone shows of it. */
/** What it's about, without a prompt that got into it. */
fun Notice.name() = cleanName(title) ?: kind.neutral()

/** The rest of it; nothing when that's only where a shell is. */
fun Notice.text() = cleanText(body).takeIf { cleanName(it) != null }.orEmpty()

private fun NoticeKind.neutral() = when (this) {
    NoticeKind.WAITING -> "An agent needs you"
    NoticeKind.DONE -> "An agent is done"
    NoticeKind.FAILED -> "An agent stopped"
    NoticeKind.PROGRAM -> "A program has news"
}

private fun Context.channels() = NotificationManagerCompat.from(this).createNotificationChannelsCompat(
    Kind.entries.map { k -> NotificationChannelCompat.Builder(k.id, k.importance).setName(k.title).setDescription(k.about).setShowBadge(k != Kind.CONNECTION).build() },
)

/**
 * Somebody else may be reading along: names and texts stay out. Android has
 * `VISIBILITY_PRIVATE` for that, but only listens to it when the phone's own
 * settings hide such things too, and most phones come with that off.
 * [present]: the owner has just unlocked it, which the keyguard says too late.
 */
private fun Context.overheard(settings: Settings?, present: Boolean): Boolean {
    val guard = getSystemService(KeyguardManager::class.java)
    return !present && settings?.lockScreenText != true && guard.isDeviceSecure && (guard.isKeyguardLocked || !getSystemService(PowerManager::class.java).isInteractive)
}

/** Shown the whole time the app is connected. */
fun connectionNotification(context: Context, hosts: List<HostView>, settings: Settings?, present: Boolean = false): Notification {
    context.channels()
    val away = hosts.filter { it.phase != Phase.Connected }
    val title = when {
        hosts.isEmpty() -> "Not connected"
        context.overheard(settings, present) -> if (away.isEmpty()) "Connected" else "Reconnecting"
        hosts.size == 1 && away.isEmpty() -> "Connected to ${hosts.nameOf(hosts[0].host)}"
        away.size == 1 -> "Reconnecting to ${hosts.nameOf(away[0].host)}"
        away.isNotEmpty() -> "Reconnecting to ${away.size} hosts"
        else -> "Connected to ${hosts.size} hosts"
    }
    val open = PendingIntent.getActivity(context, 0, Intent(context, MainActivity::class.java).setAction(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER), PendingIntent.FLAG_IMMUTABLE)
    return NotificationCompat.Builder(context, Kind.CONNECTION.id).setSmallIcon(R.drawable.ic_notification).setContentTitle(title).setContentIntent(open)
        .setOngoing(true).setShowWhen(false).setSilent(true).setCategory(NotificationCompat.CATEGORY_SERVICE)
        // Host names are nobody else's business.
        .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
        .setPublicVersion(NotificationCompat.Builder(context, Kind.CONNECTION.id).setSmallIcon(R.drawable.ic_notification).setContentTitle("Connected").setShowWhen(false).build())
        .addAction(0, "Disconnect", context.serviceIntent(ConnectionService.DISCONNECT))
        .build()
}

/** Agents and programs that have something to say while the app is in the background. */
class Notifications(private val context: Context, private val core: Core) {
    private val manager = NotificationManagerCompat.from(context)

    /** Those that may still be there, to tell them again in other words. */
    private val told = LinkedHashMap<String, Notice>()

    init {
        context.channels()
    }

    /** The phone was locked or unlocked. */
    fun retell(hosts: List<HostView>, settings: Settings, present: Boolean) {
        val there = manager.activeNotifications.filter { it.id == NOTICE }.mapNotNull { it.tag }.toSet()
        told.keys.retainAll(there)
        for (n in told.values.toList()) show(n, hosts, settings, again = true, present)
    }

    fun show(n: Notice, hosts: List<HostView>, settings: Settings, again: Boolean = false, present: Boolean = false) {
        if (Build.VERSION.SDK_INT >= 33 && context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) return
        told[n.key] = n
        while (told.size > MOST) told.remove(told.keys.first())
        val hushed = context.overheard(settings, present)
        val host = if (hushed) null else hosts.of(n.hostId)?.let { hosts.nameOf(it.host) }
        val group = "host ${n.hostId}"
        fun start(title: String) = NotificationCompat.Builder(context, n.kind.kind().id).setSmallIcon(R.drawable.ic_notification).setContentTitle(title)
            .setWhen(n.at.toLong() * 1000).setShowWhen(true)
        val built = start(if (hushed) n.kind.neutral() else n.name()).setOnlyAlertOnce(again).setContentIntent(context.follow(core, n)).setAutoCancel(true).setGroup(group).setSubText(host)
            .setCategory(if (n.kind == NoticeKind.WAITING) NotificationCompat.CATEGORY_MESSAGE else NotificationCompat.CATEGORY_STATUS)
        val body = n.text()
        if (body.isNotEmpty() && !hushed) built.setContentText(body).setStyle(NotificationCompat.BigTextStyle().bigText(body))
        if (settings.lockScreenText) built.setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
        else built.setVisibility(NotificationCompat.VISIBILITY_PRIVATE).setPublicVersion(start(n.kind.neutral()).build())
        val summary = NotificationCompat.Builder(context, n.kind.kind().id).setSmallIcon(R.drawable.ic_notification).setContentTitle(host ?: "goatty").setSubText(host).setGroup(group).setGroupSummary(true)
            .setGroupAlertBehavior(NotificationCompat.GROUP_ALERT_CHILDREN).setAutoCancel(true).setSilent(true)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE).setPublicVersion(NotificationCompat.Builder(context, n.kind.kind().id).setSmallIcon(R.drawable.ic_notification).setContentTitle("goatty").build())
        try {
            manager.notify(n.key, NOTICE, built.build())
            manager.notify(group, SUMMARY, summary.build())
        } catch (e: SecurityException) {
            android.util.Log.w("goatty", e)
        }
    }

    /** Seen or answered, here or elsewhere. */
    fun remove(key: String) {
        told.remove(key)
        manager.cancel(key, NOTICE)
        val group = "host ${key.substringBefore('/')}"
        val others = manager.activeNotifications.any { it.id == NOTICE && it.tag != key && it.notification.group == group }
        if (!others) manager.cancel(group, SUMMARY)
    }

    private companion object {
        const val NOTICE = 2
        const val SUMMARY = 3
        const val MOST = 50
    }
}

// ---- the way back into the app ----

private const val HOST = "host"
private const val SESSION = "session"
private const val TOKEN = "token"

/** Other apps can start the activity too. Only our own notifications know this. */
private fun Core.token(): String = prefs.getString(TOKEN, null) ?: UUID.randomUUID().toString().also { prefs.edit().putString(TOKEN, it).apply() }

private fun Context.follow(core: Core, n: Notice): PendingIntent {
    // Different data makes it another intent, or every notification would lead to the last one's terminal.
    val intent = Intent(this, MainActivity::class.java).setData(Uri.fromParts("goatty-notice", n.key, null)).putExtra(HOST, n.hostId).putExtra(SESSION, n.session.toLong()).putExtra(TOKEN, core.token())
    return PendingIntent.getActivity(this, 0, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
}

/** The host and session a notification of ours leads to. */
fun Intent.noticed(core: Core): Pair<String, ULong>? {
    if (data?.scheme != "goatty-notice" || getStringExtra(TOKEN) != core.token()) return null
    return (getStringExtra(HOST) ?: return null) to getLongExtra(SESSION, 0).toULong()
}
