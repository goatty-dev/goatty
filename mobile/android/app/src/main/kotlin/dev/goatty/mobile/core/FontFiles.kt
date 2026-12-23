package dev.goatty.mobile.core

import android.content.Context
import android.graphics.Typeface
import android.net.Uri
import android.provider.OpenableColumns
import dev.goatty.mobile.terminal.FontSet
import java.io.File

/** What a file somebody chose is called. */
fun Context.fileName(of: Uri): String? =
    contentResolver.query(of, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { if (it.moveToFirst()) it.getString(0) else null }

/** Fonts the user imported, by file name. The settings refer to them by it. */
object FontFiles {
    private fun dir(context: Context) = File(context.filesDir, "fonts")

    fun all(context: Context): List<String> = dir(context).list()?.sortedBy { it.lowercase() } ?: emptyList()

    fun file(context: Context, name: String): File? = File(dir(context), name).takeIf { it.name == name && it.isFile }

    /** A name for people: `JetBrainsMono-Regular.ttf` → `JetBrainsMono`. */
    fun label(name: String) = name.substringBeforeLast('.').removeSuffix("-Regular").replace('_', ' ')

    private var loaded: Triple<String?, List<String>, FontSet>? = null

    /** The terminal's fonts. Fonts that are gone are left out. */
    @Synchronized
    fun set(context: Context, main: String?, fallbacks: List<String>): FontSet {
        loaded?.let { (m, f, set) -> if (m == main && f == fallbacks) return set }
        val set = FontSet.load(context.assets, main?.let { file(context, it) }, fallbacks.mapNotNull { file(context, it) })
        loaded = Triple(main, fallbacks, set)
        return set
    }

    class Imported(val name: String, val monospaced: Boolean)

    /** Copies a font file into the app. Throws with a reason if it isn't one. */
    fun import(context: Context, from: Uri): Imported {
        val shown = context.fileName(from) ?: from.lastPathSegment ?: "font"
        val name = shown.substringAfterLast('/').replace(Regex("[^A-Za-z0-9 ._+-]"), "_").trimStart('.').ifEmpty { "font.ttf" }.takeLast(80)
        val to = File(dir(context).apply { mkdirs() }, name)
        val temp = File.createTempFile("font", null, context.filesDir)
        try {
            context.contentResolver.openInputStream(from)!!.use { input ->
                temp.outputStream().use { out ->
                    val copied = input.copyTo(LimitedStream(out, MAX_SIZE))
                    require(copied > 0) { "The file is empty." }
                }
            }
            val magic = temp.inputStream().use { it.readNBytesCompat(4) }
            require(MAGIC.any { it.contentEquals(magic) }) { "$shown isn't a font. Use a .ttf, .otf or .ttc file." }
            val face = runCatching { Typeface.Builder(temp).build() }.getOrNull()
            requireNotNull(face) { "Android can't read $shown." }
            // A new file, not new contents: the old one may be on screen.
            check(temp.renameTo(to)) { "The font can't be saved." }
            synchronized(this) { loaded = null }
            return Imported(name, FontSet.isMonospaced(face))
        } finally {
            temp.delete()
        }
    }

    fun delete(context: Context, name: String) {
        file(context, name)?.delete()
        synchronized(this) { loaded = null }
    }

    private const val MAX_SIZE = 64L * 1024 * 1024
    private val MAGIC = listOf(byteArrayOf(0, 1, 0, 0), "OTTO".toByteArray(), "true".toByteArray(), "ttcf".toByteArray())

    private fun java.io.InputStream.readNBytesCompat(n: Int): ByteArray {
        val out = ByteArray(n)
        var at = 0
        while (at < n) {
            val r = read(out, at, n - at)
            if (r < 0) break
            at += r
        }
        return out.copyOf(at)
    }

    private class LimitedStream(private val out: java.io.OutputStream, private var left: Long) : java.io.OutputStream() {
        override fun write(b: Int) = write(byteArrayOf(b.toByte()), 0, 1)
        override fun write(b: ByteArray, off: Int, len: Int) {
            left -= len
            require(left >= 0) { "The file is too large for a font." }
            out.write(b, off, len)
        }
    }
}
