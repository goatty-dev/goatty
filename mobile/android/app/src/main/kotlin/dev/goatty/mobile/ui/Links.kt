package dev.goatty.mobile.ui

import dev.goatty.mobile.ui.settings.SettingsPage
import dev.goatty.mobile.ui.ways.useCode

/**
 * Where a `goatty://` link leads. Anyone can make one, so all they do is show
 * a page: they never connect, run or change anything. The desktop's names for
 * the pages work too. Null: this app doesn't know it.
 */
fun linkTarget(link: String): Screen? {
    if (link.length > 2048 || !link.startsWith(SCHEME, ignoreCase = true)) return null
    val path = link.substring(SCHEME.length)
    if (path.any { it.isWhitespace() || it.isISOControl() || it in "@:#%" } || ".." in path) return null
    val parts = path.substringBefore('?').trimEnd('/').lowercase().split('/')
    if (parts[0] != "settings" || parts.size > 2) return null
    val page = parts.getOrNull(1) ?: return Screen.Settings
    val slug = { s: String -> s.lowercase().replace(' ', '-') }
    SettingsPage.entries.find { slug(it.title) == page || slug(it.name.replace('_', ' ')) == page }?.let { return Screen.SettingsOf(it) }
    return when (page) {
        "theme", "themes" -> Screen.Themes
        "font", "fonts" -> Screen.Fonts
        "keys", "ssh", "ssh-keys" -> Screen.Keys
        "about" -> Screen.About
        "hosts" -> Screen.Hosts
        "mouse-and-clipboard", "terminal" -> Screen.SettingsOf(SettingsPage.CLIPBOARD)
        "workspace" -> Screen.SettingsOf(SettingsPage.TABS)
        "shortcuts", "keybindings" -> Screen.SettingsOf(SettingsPage.KEYBOARD)
        "network" -> Screen.SettingsOf(SettingsPage.DATA)
        "diagnostics" -> Screen.SettingsOf(SettingsPage.TROUBLESHOOTING)
        else -> null
    }
}

fun AppState.follow(link: String) {
    // A code that the phone's own camera app found. It's asked about first.
    if (link.startsWith("goatty-pair:") || link.startsWith("goatty-ssh:")) return useCode(link)
    val to = linkTarget(link)
    when {
        to == null -> say("goatty doesn't know this link. Maybe it needs an update.")
        to in PLACES && atPlace -> goTo(to)
        else -> go(to)
    }
}

const val SCHEME = "goatty://"
