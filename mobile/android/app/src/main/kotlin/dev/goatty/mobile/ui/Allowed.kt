package dev.goatty.mobile.ui

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.SystemClock
import android.provider.Settings
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.core.app.NotificationManagerCompat
import dev.goatty.mobile.GoattyApplication
import dev.goatty.mobile.R
import dev.goatty.mobile.ui.terminal.Bottom
import kotlinx.coroutines.delay

/** The app asked by itself, and it does that once. */
private const val ASKED = "asked_for_notifications"

private const val PERMISSION = Manifest.permission.POST_NOTIFICATIONS

fun Context.notificationsAllowed() = NotificationManagerCompat.from(this).areNotificationsEnabled()

fun Context.openNotificationSettings() = startActivity(Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, packageName))

/**
 * Asks the phone to let notifications through. If the phone doesn't ask
 * anymore, because they were refused for good, [refused] is what's left: only
 * its settings help then.
 */
@Composable
fun rememberNotificationQuestion(refused: () -> Unit, answered: () -> Unit = {}): () -> Unit {
    val context = LocalContext.current
    val activity = LocalActivity.current
    val start = remember { longArrayOf(0) }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) (context.applicationContext as? GoattyApplication)?.background?.allowed()
        // Nobody says no that fast: the phone answered by itself.
        if (!granted && SystemClock.uptimeMillis() - start[0] < 400 && activity?.explains() != true) refused() else answered()
    }
    return {
        when {
            context.notificationsAllowed() -> answered()
            // Older phones have only a switch in their settings.
            Build.VERSION.SDK_INT < 33 || context.checkSelfPermission(PERMISSION) == android.content.pm.PackageManager.PERMISSION_GRANTED -> refused()
            else -> {
                start[0] = SystemClock.uptimeMillis()
                ask.launch(PERMISSION)
            }
        }
    }
}

private fun Activity.explains() = Build.VERSION.SDK_INT >= 33 && shouldShowRequestPermissionRationale(PERMISSION)

/**
 * The first time a terminal of a host is on screen, and only then: before
 * that nobody knows what it's for. [ready]: nothing else wants attention.
 */
@Composable
fun AskForNotifications(state: AppState, ready: Boolean) {
    val prefs = state.core.prefs
    val context = LocalContext.current
    var over by remember { mutableStateOf(prefs.getBoolean(ASKED, false) || context.notificationsAllowed()) }
    var open by remember { mutableStateOf(false) }
    if (over) return
    LaunchedEffect(ready) {
        if (!ready || open) return@LaunchedEffect
        // Whoever comes to type one command is looking at the prompt now.
        delay(1_500)
        open = true
    }
    if (open) NotificationSheet {
        prefs.edit().putBoolean(ASKED, true).apply()
        open = false
        over = true
    }
}

/** What for, then the phone's own question. */
@Composable
fun NotificationSheet(onDone: () -> Unit) {
    var refused by remember { mutableStateOf(false) }
    val ask = rememberNotificationQuestion({ refused = true }, onDone)
    val context = LocalContext.current
    Bottom(onDone) { leave ->
        Column(Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, bottom = 8.dp), Arrangement.spacedBy(10.dp), Alignment.CenterHorizontally) {
            IconTile(R.drawable.ic_bell, goatty.accentTone.icon.c, 60.dp, goatty.accentTone.container.c)
            Text(
                if (refused) "Your phone keeps goatty silent" else "Know when you're needed", Modifier.padding(top = 6.dp),
                goatty.text.c, style = MaterialTheme.typography.titleLarge, textAlign = TextAlign.Center,
            )
            Text(
                if (refused) "Turn notifications on in the phone's settings." else "goatty tells you when an agent has a question or is done, and shows that it stays connected.",
                color = goatty.muted.c, style = MaterialTheme.typography.bodyLarge, textAlign = TextAlign.Center,
            )
            Column(Modifier.fillMaxWidth().padding(top = 10.dp), Arrangement.spacedBy(8.dp)) {
                if (refused) {
                    PrimaryButton("Phone settings", R.drawable.ic_sliders, Modifier.fillMaxWidth()) {
                        context.openNotificationSettings()
                        onDone()
                    }
                } else {
                    PrimaryButton("Allow", R.drawable.ic_bell, Modifier.fillMaxWidth(), onClick = ask)
                }
                QuietButton("Not now", R.drawable.ic_x, Modifier.fillMaxWidth()) { leave(onDone) }
            }
        }
    }
}
