package dev.goatty.mobile

import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.lifecycle.lifecycleScope
import dev.goatty.mobile.background.noticed
import dev.goatty.mobile.core.AppLock
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.core.Target
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Broken
import dev.goatty.mobile.ui.Root
import dev.goatty.mobile.ui.follow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private val app get() = application as GoattyApplication
    private val state get() = app.state.getOrNull()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        window.isNavigationBarContrastEnforced = false
        state?.let { s ->
            veil(s.core.settings.value, false)
            lifecycleScope.launch {
                s.core.settings.map { listOf(it.blockScreenshots, it.hideInSwitcher, it.appLock) }.distinctUntilChanged().collect { veil(s.core.settings.value, false) }
            }
            // From the list of recent apps, it's what was already followed.
            if (savedInstanceState == null && intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY == 0) follow(s, intent)
        }
        setContent { app.state.fold({ Root(it) }, { Broken(it) }) }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        state?.let { follow(it, intent) }
    }

    /** A notification or a link: both only lead somewhere. */
    private fun follow(state: AppState, intent: Intent) {
        val notice = intent.noticed(state.core)
        val link = intent.takeIf { it.action == Intent.ACTION_VIEW }?.dataString
        when {
            notice != null -> state.enter { state.open(Target.Session(notice.first, notice.second)) }
            link != null -> state.enter { state.follow(link) }
        }
    }

    override fun onStart() {
        super.onStart()
        val s = state ?: return
        s.lock.returned(s.core.settings.value.appLock)
        app.background?.entered(s.core.settings.value)
    }

    override fun onResume() {
        super.onResume()
        state?.let { veil(it.core.settings.value, false) }
    }

    override fun onPause() {
        state?.let { veil(it.core.settings.value, true) }
        super.onPause()
    }

    override fun onStop() {
        state?.let {
            it.leave()
            it.lock.left()
            app.background?.left(it.core.settings.value)
        }
        super.onStop()
    }

    /** What others see of the app: the switcher's picture, screenshots, shared screens. */
    private fun veil(settings: Settings, leaving: Boolean) {
        // A lock that shows everything in the switcher wouldn't be one.
        val hidden = settings.hideInSwitcher || settings.appLock != AppLock.OFF
        val secure = if (Build.VERSION.SDK_INT >= 33) {
            setRecentsScreenshotEnabled(!hidden)
            settings.blockScreenshots
        } else {
            settings.blockScreenshots || (hidden && leaving)
        }
        if (secure) window.addFlags(WindowManager.LayoutParams.FLAG_SECURE) else window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
    }
}
