package dev.goatty.mobile

import android.app.Application
import dev.goatty.mobile.background.Background
import dev.goatty.mobile.core.Core
import dev.goatty.mobile.ui.AppState
import kotlinx.coroutines.MainScope

class GoattyApplication : Application() {
    /**
     * The core and where the user is in the app, or why it couldn't start.
     * Kept here, so that terminals outlive the activity.
     */
    val state: Result<AppState> by lazy { runCatching { AppState(Core(this), MainScope()) } }

    val background: Background? by lazy { state.getOrNull()?.let { Background(this, it) } }
}
