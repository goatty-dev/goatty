package dev.goatty.mobile.core

import java.nio.ByteBuffer

/** The calls made for every frame, without the bindings' copying. */
object Native {
    /** What [layoutVersion] must say: the display list as this app reads it. */
    const val LAYOUT = 1

    init {
        System.loadLibrary("goatty_mobile")
    }

    external fun layoutVersion(): Int

    /**
     * Writes a pane's frame into [buffer] (direct, native byte order).
     * Returns its size, `-n` when it needs `n` bytes, 0 when the pane is gone.
     */
    external fun frame(pane: Long, buffer: ByteBuffer, forget: Boolean): Int

    /** Copies an image of the last frame into [buffer] as RGBA. */
    external fun image(pane: Long, id: Long, buffer: ByteBuffer): Boolean

    /** The lines and blocks of a character, see `shapes.rs`. */
    external fun shape(character: Int, width: Float, height: Float, fontSize: Float): FloatArray

    external fun startLog(verbose: Boolean)
}
