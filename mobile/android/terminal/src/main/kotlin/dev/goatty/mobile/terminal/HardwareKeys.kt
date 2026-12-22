package dev.goatty.mobile.terminal

import android.view.KeyCharacterMap
import android.view.KeyEvent
import dev.goatty.mobile.core.KeyCode
import dev.goatty.mobile.core.KeyInput
import dev.goatty.mobile.core.KeyMods
import dev.goatty.mobile.core.KeyPhase

fun modsOf(meta: Int) = KeyMods(
    ctrl = meta and KeyEvent.META_CTRL_ON != 0,
    // The right Alt is AltGr: it picks a character, it isn't a modifier.
    alt = meta and KeyEvent.META_ALT_LEFT_ON != 0 || (meta and KeyEvent.META_ALT_ON != 0 && meta and KeyEvent.META_ALT_RIGHT_ON == 0),
    shift = meta and KeyEvent.META_SHIFT_ON != 0,
    logo = meta and KeyEvent.META_META_ON != 0,
)

/** Turns Android's key events into the core's, dead keys included. */
class HardwareKeys {
    private var dead = 0

    /** Null: not a key for the terminal, or a dead key waiting for its letter. */
    fun map(e: KeyEvent): KeyInput? {
        val phase = when {
            e.action == KeyEvent.ACTION_UP -> KeyPhase.RELEASE
            e.repeatCount > 0 -> KeyPhase.REPEAT
            else -> KeyPhase.PRESS
        }
        val code = named(e.keyCode)
        if (code != null) {
            if (phase != KeyPhase.RELEASE) dead = 0
            return KeyInput(code, modsOf(e.metaState), phase)
        }
        val layout = e.metaState and (KeyEvent.META_SHIFT_MASK or KeyEvent.META_ALT_RIGHT_ON or KeyEvent.META_CAPS_LOCK_ON or KeyEvent.META_NUM_LOCK_ON)
        val withAlt = if (layout and KeyEvent.META_ALT_RIGHT_ON != 0) layout or KeyEvent.META_ALT_ON else layout
        var c = e.getUnicodeChar(withAlt)
        if (c and KeyCharacterMap.COMBINING_ACCENT != 0) {
            if (phase == KeyPhase.PRESS) dead = c and KeyCharacterMap.COMBINING_ACCENT_MASK
            return null
        }
        if (c == 0) return null
        if (dead != 0 && phase == KeyPhase.PRESS) {
            KeyCharacterMap.getDeadChar(dead, c).takeIf { it != 0 }?.let { c = it }
            dead = 0
        }
        val base = e.getUnicodeChar(0).takeIf { it != 0 && it and KeyCharacterMap.COMBINING_ACCENT == 0 }
        return KeyInput(KeyCode.Text(String(Character.toChars(c))), modsOf(e.metaState), phase, base?.let { String(Character.toChars(it)) })
    }

    private fun named(code: Int): KeyCode? = when (code) {
        KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> KeyCode.Enter
        KeyEvent.KEYCODE_DEL -> KeyCode.Backspace
        KeyEvent.KEYCODE_FORWARD_DEL -> KeyCode.Delete
        KeyEvent.KEYCODE_TAB -> KeyCode.Tab
        KeyEvent.KEYCODE_ESCAPE -> KeyCode.Escape
        KeyEvent.KEYCODE_SPACE -> KeyCode.Space
        KeyEvent.KEYCODE_DPAD_UP -> KeyCode.Up
        KeyEvent.KEYCODE_DPAD_DOWN -> KeyCode.Down
        KeyEvent.KEYCODE_DPAD_LEFT -> KeyCode.Left
        KeyEvent.KEYCODE_DPAD_RIGHT -> KeyCode.Right
        KeyEvent.KEYCODE_MOVE_HOME -> KeyCode.Home
        KeyEvent.KEYCODE_MOVE_END -> KeyCode.End
        KeyEvent.KEYCODE_PAGE_UP -> KeyCode.PageUp
        KeyEvent.KEYCODE_PAGE_DOWN -> KeyCode.PageDown
        KeyEvent.KEYCODE_INSERT -> KeyCode.Insert
        in KeyEvent.KEYCODE_F1..KeyEvent.KEYCODE_F12 -> KeyCode.F((code - KeyEvent.KEYCODE_F1 + 1).toUByte())
        else -> null
    }

    companion object {
        /** Keys that are Android's, not the terminal's. */
        fun isSystem(code: Int) = when (code) {
            KeyEvent.KEYCODE_BACK, KeyEvent.KEYCODE_HOME, KeyEvent.KEYCODE_APP_SWITCH, KeyEvent.KEYCODE_POWER,
            KeyEvent.KEYCODE_VOLUME_UP, KeyEvent.KEYCODE_VOLUME_DOWN, KeyEvent.KEYCODE_VOLUME_MUTE,
            KeyEvent.KEYCODE_CAMERA, KeyEvent.KEYCODE_ASSIST, KeyEvent.KEYCODE_SLEEP, KeyEvent.KEYCODE_WAKEUP,
            // What KeyEvent.isMediaSessionKey() says from Android 12 on.
            KeyEvent.KEYCODE_MEDIA_PLAY, KeyEvent.KEYCODE_MEDIA_PAUSE, KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE,
            KeyEvent.KEYCODE_MUTE, KeyEvent.KEYCODE_HEADSETHOOK, KeyEvent.KEYCODE_MEDIA_STOP,
            KeyEvent.KEYCODE_MEDIA_NEXT, KeyEvent.KEYCODE_MEDIA_PREVIOUS, KeyEvent.KEYCODE_MEDIA_REWIND,
            KeyEvent.KEYCODE_MEDIA_RECORD, KeyEvent.KEYCODE_MEDIA_FAST_FORWARD,
            -> true
            else -> false
        }

        fun isModifier(code: Int) = KeyEvent.isModifierKey(code) || code == KeyEvent.KEYCODE_CAPS_LOCK || code == KeyEvent.KEYCODE_NUM_LOCK
    }
}
