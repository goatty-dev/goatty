package dev.goatty.mobile.core

import java.io.InputStream

/** The first [n] bytes. `readNBytes` needs Android 13. */
fun InputStream.readUpTo(n: Int): ByteArray {
    val out = ByteArray(n)
    var at = 0
    while (at < n) {
        val r = read(out, at, n - at)
        if (r < 0) break
        at += r
    }
    return out.copyOf(at)
}
