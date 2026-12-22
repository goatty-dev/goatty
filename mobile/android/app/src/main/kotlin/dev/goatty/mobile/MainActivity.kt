package dev.goatty.mobile

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import dev.goatty.mobile.ui.Broken
import dev.goatty.mobile.ui.Root
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private val state get() = (application as GoattyApplication).state

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        window.isNavigationBarContrastEnforced = false
        setContent { state.fold({ Root(it) }, { Broken(it) }) }
    }

    override fun onStart() {
        super.onStart()
        foreground(true)
    }

    override fun onStop() {
        foreground(false)
        super.onStop()
    }

    private fun foreground(on: Boolean) {
        val core = state.getOrNull()?.core ?: return
        // One after the other, whatever thread they run on.
        core.foreground.trySend(on)
    }
}
