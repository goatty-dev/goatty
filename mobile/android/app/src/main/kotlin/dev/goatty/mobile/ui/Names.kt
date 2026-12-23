package dev.goatty.mobile.ui

/**
 * Names for people, from what programs and shells call themselves. Many shells
 * put their whole prompt into the title, with signs only their own font has.
 * Every name from a terminal goes through here, so none of that gets out.
 */

/** A name for what runs in a terminal: its title, else the program's name, else the folder's. */
fun nameOf(title: String?, process: String?, cwd: String?): String =
    title?.let { cleanName(it, cwd) }
        ?: process?.let { p -> cleanName(p.trim().removePrefix("-").substringAfterLast('/')) }
        ?: cwd?.trimEnd('/')?.substringAfterLast('/')?.let(::readable)?.ifEmpty { null }
        ?: "Shell"

/**
 * [title] without its prompt; null when there was nothing else in it. [cwd]
 * helps to recognise the folder a prompt starts with.
 */
fun cleanName(title: String, cwd: String? = null): String? {
    val lines = title.replace(ESCAPES, "").lines()
    // Of a prompt with several lines, the one with the command says more than the one with the folder.
    return lines.firstNotNullOfOrNull { l -> COMMAND.find(l)?.let { line(l.substring(it.range.last + 1), cwd) } } ?: lines.firstNotNullOfOrNull { line(it, cwd) }
}

/** The first line of a typed command without the prompt before it; null if it can't be told from the prompt. */
fun cleanCommand(command: String): String? {
    val lines = command.replace(ESCAPES, "").lines()
    val typed = lines.firstNotNullOfOrNull { l -> (COMMAND.find(l) ?: AT_PLACE.find(l))?.let { l.substring(it.range.last + 1) } } ?: lines.firstOrNull { it.isNotBlank() } ?: return null
    // What's left with such a sign in it is a part of the prompt.
    if (GLYPHS.containsMatchIn(typed)) return null
    return readable(typed).removePrefix("$ ").removePrefix("% ").removePrefix("# ").trim().takeIf { it.any(Char::isLetterOrDigit) }
}

/** Text of a program over several lines, without what the app can't show. */
fun cleanText(text: String): String = text.replace(ESCAPES, "").lines().map(::readable).filter { it.isNotEmpty() }.joinToString("\n")

/** Private use: symbols that only patched fonts have. */
private val GLYPHS = Regex("[\\x{E000}-\\x{F8FF}\\x{F0000}-\\x{FFFFD}\\x{100000}-\\x{10FFFD}]")

/** Branch signs and separators, which only prompts use. */
private val POWERLINE = Regex("[\\x{E0A0}-\\x{E0D7}]")

private val ESCAPES = Regex("\\x1B(?:\\[[0-?]*[ -/]*[@-~]|\\][^\\x07\\x1B]*(?:\\x07|\\x1B\\\\)?|[@-Z\\\\-_])")

/** Controls, and marks that turn the direction of what follows. Joiners stay: emoji and some scripts need them. */
private val UNSEEN = Regex("[\\p{Cc}\\x{200B}\\x{2028}\\x{2029}\\x{202A}-\\x{202E}\\x{2060}\\x{2066}-\\x{2069}\\x{FEFF}\\x{FFFC}\\x{FFFD}]")

/** Lines and blocks around a prompt. */
private val FRAME = Regex("^[\\x{2500}-\\x{259F}\\s]+|[\\x{2500}-\\x{259F}\\s]+$")

private val SPACES = Regex("[\\s\\x{A0}]+")

/** Everything up to a sign that nothing but a prompt has. */
private val COMMAND = Regex("^.*?(?:[❯➜»⟩]|(?<=^|\\s)λ)\\s+(?=\\S)") // ui-text: what prompts look like, never shown

private const val USER = "[\\p{L}_][\\p{L}\\p{N}_.-]*@(?:[\\p{L}_][\\p{L}\\p{N}_.-]*|\\d+\\.\\d+\\.\\d+\\.\\d+)"
private const val PATH = "(?:~[^\\s/:]*(?:/[^\\s:]*)?|(?:\\.{1,2}|…)?/[^\\s:]*|[A-Za-z]:[\\\\/]\\S*)" // ui-text: what prompts look like, never shown

/** `user@host:~/folder$ `, with a command after it. */
private val AT_PLACE = Regex("^\\s*\\[?(?:$USER(?:[: ]\\s*\\S+)?|$PATH)\\]?\\s*[$%#>]\\s+(?=\\S)")
private val ONLY_USER = Regex("$USER:?")
private val ONLY_PATH = Regex("$PATH/?|~/.*")
private val WITH_USER = Regex("^$USER(?::\\s*|\\s+)")
private val STARTS_AT_PATH = Regex("^$PATH\\s+")

/** Signs a prompt starts or ends with, and those it says how things are with. */
private const val SIGNS = "❯➜λ»›⟩$%#>" // ui-text: what prompts look like, never shown
private const val STATES = "✗✘✔✓⇡⇣⇕⇅±●○✚✖…" // ui-text: what prompts look like, never shown
private val BEFORE = Regex("^(?:(?:[❯➜»›⟩]\\s*)|(?:[λ$%#>](?:\\s+|$)))+") // ui-text: what prompts look like, never shown
private val AFTER = Regex("(?:\\s+[$SIGNS$STATES]+|[❯➜»⟩])+$") // ui-text: what prompts look like, never shown

/** What prompts say about a folder: branch, state, tools, time. */
private val GIT = Regex("^on\\s+\\S+(?:\\s+(?:[\\[(]|via|is|took|at).*)?$|^(?:via|took)\\s.*|^git:\\(.*|^\\(.*\\).*|^\\[.*\\].*|^[$STATES$SIGNS]+$", RegexOption.IGNORE_CASE)

private fun readable(line: String) = line.replace(GLYPHS, " ").replace(UNSEEN, " ").replace(SPACES, " ").trim()

private fun line(raw: String, cwd: String?): String? {
    val parts = raw.split(GLYPHS).map(::readable).filter { it.isNotEmpty() }
    val folder = cwd?.trimEnd('/')?.substringAfterLast('/')
    fun place(s: String) = ONLY_PATH.matches(s) || ONLY_USER.matches(s) || s == cwd || s == folder
    if (parts.size > 1 && (POWERLINE.containsMatchIn(raw) || place(parts.first()))) return null

    var text = readable(raw).replace(FRAME, "")
    AT_PLACE.find(text)?.let { text = text.substring(it.range.last + 1) }
    text = text.replace(BEFORE, "").replace(AFTER, "").trim()
    if (ONLY_USER.matches(text)) return null
    // `me@box: vim notes` is about vim.
    WITH_USER.find(text)?.let { text = text.substring(it.range.last + 1).trim() }
    val bare = text.trimEnd('$', '%', '#', '>', ']').removePrefix("[").trim()
    if (ONLY_PATH.matches(bare) || ONLY_USER.matches(bare) || WITH_USER.find(bare)?.let { bare.length - it.value.length <= 64 && ' ' !in bare.substring(it.value.length) } == true) return null
    // `~/code on main` or `api git:(main)`: a prompt that lost its signs.
    val more = STARTS_AT_PATH.find(text)?.let { text.substring(it.range.last + 1) } ?: folder?.takeIf { text.startsWith("$it ") }?.let { text.substring(it.length + 1) } ?: text.substringAfter(' ', "").takeIf { it.startsWith("git:(") }
    if (more != null && GIT.matches(more)) return null
    return text.takeIf { t -> t.codePoints().anyMatch { Character.isLetterOrDigit(it) || (Character.getType(it) == Character.OTHER_SYMBOL.toInt() && String(Character.toChars(it)) !in STATES) } }
}
