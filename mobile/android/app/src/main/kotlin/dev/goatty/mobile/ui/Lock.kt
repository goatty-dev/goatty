package dev.goatty.mobile.ui

import android.app.Activity
import android.app.KeyguardManager
import android.content.Context
import android.hardware.biometrics.BiometricManager.Authenticators
import android.hardware.biometrics.BiometricPrompt
import android.os.Build
import android.os.CancellationSignal
import android.os.SystemClock
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import dev.goatty.mobile.R
import dev.goatty.mobile.core.AppLock

/**
 * Whether the app waits for the phone's owner. While [locked], nothing of it
 * is on screen, not even behind something else.
 */
class Lock(setting: AppLock, private val clock: () -> Long = SystemClock::elapsedRealtime) {
    var locked by mutableStateOf(setting != AppLock.OFF)
        private set
    private var leftAt = 0L

    /** The prompt is up: it covers the app, which isn't leaving it. */
    var asking = false

    /** Asked by itself already. Whoever said no isn't asked again until they come back. */
    var offered = false

    fun left() {
        if (!asking) offered = false
        if (!locked) leftAt = clock()
    }

    fun returned(setting: AppLock) {
        val after = setting.minutes() ?: return
        if (leftAt != 0L && clock() - leftAt >= after * 60_000) locked = true
    }

    fun open() {
        locked = false
        leftAt = 0
    }

    private fun AppLock.minutes(): Long? = when (this) {
        AppLock.OFF -> null
        AppLock.ON_OPEN -> 0
        AppLock.AFTER_MINUTE -> 1
        AppLock.AFTER_FIVE -> 5
        AppLock.AFTER_FIFTEEN -> 15
    }
}

/** Without a screen lock there's nobody to ask, and nothing to lock with. */
fun Context.hasScreenLock(): Boolean = getSystemService(KeyguardManager::class.java).isDeviceSecure

/** Asks for the owner: finger, face, or the phone's own code. [done] says why it failed; null: it's them. */
fun Activity.askOwner(title: String, done: (String?) -> Unit) {
    val prompt = BiometricPrompt.Builder(this).setTitle(title).apply {
        if (Build.VERSION.SDK_INT >= 30) {
            setAllowedAuthenticators(Authenticators.BIOMETRIC_WEAK or Authenticators.DEVICE_CREDENTIAL)
        } else {
            @Suppress("DEPRECATION") setDeviceCredentialAllowed(true)
        }
    }.build()
    prompt.authenticate(CancellationSignal(), mainExecutor, object : BiometricPrompt.AuthenticationCallback() {
        override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) = done(null)
        override fun onAuthenticationError(code: Int, why: CharSequence) = done(why.toString())
    })
}

@Composable
fun LockScreen(state: AppState) {
    val activity = LocalActivity.current
    val lifecycle = LocalLifecycleOwner.current
    fun ask() {
        val a = activity ?: return
        // The lock was removed from the phone: this one can't hold any longer.
        if (!a.hasScreenLock()) return state.lock.open()
        if (state.lock.asking) return
        state.lock.asking = true
        a.askOwner("Unlock goatty") { why ->
            state.lock.asking = false
            if (why == null) state.lock.open()
        }
    }
    LaunchedEffect(lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            if (!state.lock.offered) ask()
            state.lock.offered = true
        }
    }
    Locked(::ask)
}

@Composable
fun Locked(onUnlock: () -> Unit = {}) {
    Column(Modifier.fillMaxSize().padding(24.dp), Arrangement.spacedBy(20.dp, Alignment.CenterVertically), Alignment.CenterHorizontally) {
        Logo(96.dp)
        Text("goatty is locked", color = goatty.text.c, style = MaterialTheme.typography.headlineSmall, textAlign = TextAlign.Center)
        PrimaryButton("Unlock", R.drawable.ic_lock, onClick = onUnlock)
    }
}
