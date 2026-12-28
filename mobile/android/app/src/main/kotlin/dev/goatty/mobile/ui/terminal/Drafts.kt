package dev.goatty.mobile.ui.terminal

import android.content.Context
import android.util.AtomicFile
import org.json.JSONArray
import java.io.File

/**
 * What was written in the composer: a draft for each session, and what was
 * sent. Only on this phone, and in no backup.
 */
class Drafts(context: Context) {
    private val dir = File(context.noBackupFilesDir, "composer").apply { mkdirs() }

    private fun file(host: String, session: ULong) = AtomicFile(File(dir, "$host-$session.txt"))

    fun load(host: String, session: ULong): String = runCatching { file(host, session).readFully().decodeToString() }.getOrDefault("")

    fun save(host: String, session: ULong, text: String) {
        val f = file(host, session)
        if (text.isEmpty()) f.delete() else write(f, text)
    }

    fun history(): List<String> = runCatching {
        JSONArray(AtomicFile(File(dir, HISTORY)).readFully().decodeToString()).let { a -> List(a.length()) { a.getString(it) } }
    }.getOrDefault(emptyList())

    /** Newest first, each text once. */
    fun sent(text: String) {
        if (text.isBlank() || text.length > 20_000) return
        write(AtomicFile(File(dir, HISTORY)), JSONArray((listOf(text) + (history() - text)).take(50)).toString())
    }

    fun forgetHistory() = AtomicFile(File(dir, HISTORY)).delete()

    private fun write(f: AtomicFile, text: String) {
        val out = f.startWrite()
        try {
            out.write(text.toByteArray())
            f.finishWrite(out)
        } catch (e: java.io.IOException) {
            f.failWrite(out)
        }
    }

    private companion object {
        const val HISTORY = "history.json"
    }
}
