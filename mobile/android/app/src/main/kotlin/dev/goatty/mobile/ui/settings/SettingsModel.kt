package dev.goatty.mobile.ui.settings

import androidx.annotation.DrawableRes
import dev.goatty.mobile.BuildConfig
import dev.goatty.mobile.R
import dev.goatty.mobile.core.ConfirmPaste
import dev.goatty.mobile.core.CtrlBackspaceSends
import dev.goatty.mobile.core.Cursor
import dev.goatty.mobile.core.FontFiles
import dev.goatty.mobile.core.InputMode
import dev.goatty.mobile.core.LinkMouse
import dev.goatty.mobile.core.LinkTap
import dev.goatty.mobile.core.MenuClick
import dev.goatty.mobile.core.Prediction
import dev.goatty.mobile.core.ProgramClipboard
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.ui.Screen
import kotlin.math.roundToInt

/*
 * All settings as data. The pages are drawn from this list by one piece of
 * code, so spacing, separators and sliders are the same everywhere, and the
 * search (docs/architecture.md, "Settings") only has to look through it.
 */

/** One setting. [words]: what else someone might call it, for the search. */
sealed interface Setting {
    val title: String
    val words: String
}

class Toggle(
    override val title: String,
    val detail: String? = null,
    override val words: String = "",
    val get: (Settings) -> Boolean,
    val set: Settings.(Boolean) -> Settings,
) : Setting

class Choice<T>(val value: T, val label: String, val detail: String? = null)

class Pick<T>(
    override val title: String,
    val choices: List<Choice<T>>,
    override val words: String = "",
    /** Short enough to show all choices next to each other. */
    val inline: Boolean = false,
    val get: (Settings) -> T,
    val set: Settings.(T) -> Settings,
) : Setting

class Amount(
    override val title: String,
    val range: ClosedFloatingPointRange<Float>,
    val step: Float,
    override val words: String = "",
    val show: (Float) -> String = ::plain,
    val get: (Settings) -> Float,
    val set: Settings.(Float) -> Settings,
) : Setting

/** Leads to a page of its own. */
class Link(
    override val title: String,
    @param:DrawableRes val icon: Int,
    val to: Screen,
    override val words: String = "",
    val now: (Settings) -> String? = { null },
) : Setting

/** Does something at once. */
class Act(override val title: String, val detail: String?, @param:DrawableRes val icon: Int, val what: Deed, override val words: String = "") : Setting

enum class Deed { FORGET_COMPOSER }

class Section(val title: String?, val settings: List<Setting>)

private fun section(title: String?, vararg settings: Setting) = Section(title, settings.toList())

fun plain(v: Float) = "%.1f".format(java.util.Locale.ROOT, v).removeSuffix(".0")

enum class SettingsPage(val title: String, @param:DrawableRes val icon: Int, val summary: String) {
    APPEARANCE("Appearance", R.drawable.ic_palette, "Theme, font, text size, cursor"),
    KEYBOARD("Keyboard", R.drawable.ic_keyboard, "How typing works"),
    KEY_BAR("Key bar", R.drawable.ic_command, "Keys, height, vibration"),
    COMPOSER("Composer", R.drawable.ic_pencil, "Write first, then send"),
    TOUCH("Touch and screen", R.drawable.ic_hand, "Taps, gestures, volume keys"),
    CLIPBOARD("Copy and paste", R.drawable.ic_clipboard_paste, "Selecting, safe pasting"),
    MOUSE("Mouse and trackpad", R.drawable.ic_mouse_pointer, "Scrolling, clicks"),
    TROUBLESHOOTING("Troubleshooting", R.drawable.ic_stethoscope, "Drawing times"),
    ;

    val sections: List<Section> by lazy {
        when (this) {
            APPEARANCE -> listOf(
                section(
                    null,
                    Link("Theme", R.drawable.ic_palette, Screen.Themes, "color dark light mode"),
                    Link("Font", R.drawable.ic_case_sensitive, Screen.Fonts, "typeface nerd icons fallback") { it.font?.let(FontFiles::label) ?: "JetBrains Mono" },
                ),
                section(
                    "Text",
                    Amount("Text size", 6f..32f, 1f, "font zoom", get = { it.fontSize }) { copy(fontSize = it) },
                    Amount("Line height", 1f..2f, 0.05f, "spacing", { "%.2f".format(java.util.Locale.ROOT, it) }, { it.lineHeight }) { copy(lineHeight = it) },
                    Amount("Space around the text", 0f..48f, 2f, "padding margin", get = { it.padding }) { copy(padding = it) },
                    Toggle("Ligatures", "Joins signs like != if the font can", "font", { it.ligatures }) { copy(ligatures = it) },
                ),
                section(
                    "Cursor",
                    Pick("Shape", listOf(Choice(Cursor.BLOCK, "Block"), Choice(Cursor.BAR, "Bar"), Choice(Cursor.UNDERLINE, "Underline")), "cursor caret", true, { it.cursor }) { copy(cursor = it) },
                    Toggle("Blink", words = "cursor", get = { it.cursorBlink }) { copy(cursorBlink = it) },
                ),
            )
            KEYBOARD -> listOf(
                section(
                    "On-screen keyboard",
                    Pick(
                        "Typing",
                        listOf(
                            Choice(InputMode.DIRECT, "Keys", "Every key goes to the terminal at once"),
                            Choice(InputMode.COMPOSING, "Words", "With suggestions and swiping, for every language"),
                            Choice(InputMode.COMPOSER, "Composer", "A text field, sent as a whole"),
                        ),
                        "input mode ime autocorrect swipe", get = { it.inputMode },
                    ) { copy(inputMode = it) },
                    Pick(
                        "Show typed text early",
                        listOf(
                            Choice(Prediction.AUTO, "On slow connections"),
                            Choice(Prediction.ALWAYS, "Always"),
                            Choice(Prediction.NEVER, "Never", "Only what the host has answered"),
                        ),
                        "prediction local echo latency lag", get = { it.prediction },
                    ) { copy(prediction = it) },
                ),
                section(
                    "Shortcuts",
                    Pick(
                        "Ctrl+Backspace sends", listOf(Choice(CtrlBackspaceSends.ESC_BACKSPACE, "Esc, Backspace"), Choice(CtrlBackspaceSends.CTRL_W, "Ctrl+W"), Choice(CtrlBackspaceSends.CTRL_H, "Ctrl+H")),
                        "delete word", get = { it.ctrlBackspace },
                    ) { copy(ctrlBackspace = it) },
                    Toggle("Ctrl+Delete sends Alt+D", words = "delete word", get = { it.ctrlDeleteAltD }) { copy(ctrlDeleteAltD = it) },
                ),
            )
            KEY_BAR -> listOf(
                section(null, Link("Keys and rows", R.drawable.ic_command, Screen.KeyBar, "layout edit extra keys programs") { "Choose what is in the bar" }),
                section(
                    "Feel",
                    Toggle("Vibrate", "When a key is pressed", "haptic feedback", { it.haptics }) { copy(haptics = it) },
                    Amount("Key height", 34f..64f, 2f, "size", get = { it.keyHeight }) { copy(keyHeight = it) },
                    Amount("Repeat every", 20f..200f, 10f, "hold delay speed", { "${it.roundToInt()} ms" }, { it.keyRepeatMs.toFloat() }) { copy(keyRepeatMs = it.roundToInt().toUInt()) },
                ),
                section(
                    "With a real keyboard",
                    Toggle("Hide the key bar", words = "hardware bluetooth", get = { it.hideBarWithKeyboard }) { copy(hideBarWithKeyboard = it) },
                ),
            )
            COMPOSER -> listOf(
                section(
                    null,
                    Toggle("Press Enter after sending", "Runs the command at once", "send", { it.composerEnter }) { copy(composerEnter = it) },
                    Toggle("Open for coding agents", "When one is in front", "claude codex ai", { it.composerForAgents }) { copy(composerForAgents = it) },
                ),
                section("Privacy", Act("Forget sent texts", "Empties the composer's history", R.drawable.ic_trash, Deed.FORGET_COMPOSER, "history clear")),
            )
            TOUCH -> listOf(
                section(
                    "Taps",
                    Pick(
                        "Tap on a link", listOf(Choice(LinkTap.ASK, "Show where it goes"), Choice(LinkTap.OPEN, "Open web pages at once"), Choice(LinkTap.OFF, "Nothing")),
                        "url open", get = { it.linkTap },
                    ) { copy(linkTap = it) },
                    Pick(
                        "Two-finger tap",
                        listOf(
                            Choice(MenuClick.MENU, "Terminal menu", "Programs that use the mouse get the click"),
                            Choice(MenuClick.ALWAYS, "Terminal menu, always"),
                            Choice(MenuClick.PASTE, "Copy or paste"),
                            Choice(MenuClick.OFF, "Nothing"),
                        ),
                        "right click context menu", get = { it.menuClick },
                    ) { copy(menuClick = it) },
                ),
                section(
                    "Gestures",
                    Toggle("Pinch to change the text size", words = "zoom", get = { it.pinchZoom }) { copy(pinchZoom = it) },
                    Toggle("Swipe between sessions", words = "tabs", get = { it.swipeSessions }) { copy(swipeSessions = it) },
                ),
                section(
                    "Phone",
                    Toggle("Volume keys change the text size", words = "buttons zoom", get = { it.volumeKeysResize }) { copy(volumeKeysResize = it) },
                    Toggle("Keep the screen on", "While a terminal is open", "sleep timeout awake", { it.keepScreenOn }) { copy(keepScreenOn = it) },
                ),
            )
            CLIPBOARD -> listOf(
                section(
                    "Copy",
                    Toggle("Copy when selecting", words = "auto selection", get = { it.autoCopy }) { copy(autoCopy = it) },
                    Toggle("Unselect after copying", words = "clear selection", get = { it.clearAfterCopy }) { copy(clearAfterCopy = it) },
                    Pick(
                        "Programs may copy", listOf(Choice(ProgramClipboard.NOTIFY, "Yes, and tell me"), Choice(ProgramClipboard.QUIET, "Yes"), Choice(ProgramClipboard.DENY, "No")),
                        "osc 52 clipboard access", get = { it.programClipboard },
                    ) { copy(programClipboard = it) },
                ),
                section(
                    "Paste",
                    Pick(
                        "Ask before pasting",
                        listOf(
                            Choice(ConfirmPaste.SUSPICIOUS, "When it looks risky", "Commands and hidden characters"),
                            Choice(ConfirmPaste.MULTILINE, "Also for several lines"),
                            Choice(ConfirmPaste.NEVER, "Never"),
                        ),
                        "confirm warning safety multiline", get = { it.confirmPaste },
                    ) { copy(confirmPaste = it) },
                ),
            )
            MOUSE -> listOf(
                section(
                    "Scrolling",
                    Amount("Lines per wheel step", 1f..20f, 1f, "scroll speed", get = { it.scrollLines.toFloat() }) { copy(scrollLines = it.roundToInt().toUInt()) },
                    Amount("Trackpad speed", 25f..400f, 25f, "touchpad scroll", { "${it.roundToInt()} %" }, { it.touchpadSpeed.toFloat() }) { copy(touchpadSpeed = it.roundToInt().toUInt()) },
                ),
                section(
                    "Clicks",
                    Pick("Open links with", listOf(Choice(LinkMouse.CTRL_CLICK, "Ctrl+click"), Choice(LinkMouse.CLICK, "Click"), Choice(LinkMouse.OFF, "Nothing")), "url", true, { it.linkMouse }) { copy(linkMouse = it) },
                    Toggle("Middle click pastes", words = "primary selection", get = { it.middleClickPastes }) { copy(middleClickPastes = it) },
                ),
            )
            TROUBLESHOOTING -> listOf(
                section(null, Toggle("Show drawing times", "Over the terminal", "stats fps debug performance latency", { it.showStats }) { copy(showStats = it) }),
            )
        }
    }
}

/** What the settings start with, by what one wants to change. */
class Shelf(val title: String, val pages: List<SettingsPage>, val links: List<Link> = emptyList())

val SHELVES = listOf(
    Shelf("Terminal", listOf(SettingsPage.APPEARANCE, SettingsPage.TOUCH, SettingsPage.CLIPBOARD)),
    Shelf("Input", listOf(SettingsPage.KEYBOARD, SettingsPage.KEY_BAR, SettingsPage.COMPOSER, SettingsPage.MOUSE)),
    Shelf("Connections", emptyList(), listOf(Link("SSH keys", R.drawable.ic_key_round, Screen.Keys, "login identity") { "Sign in without passwords" })),
    Shelf("goatty", listOf(SettingsPage.TROUBLESHOOTING), listOf(Link("About", R.drawable.ic_info, Screen.About, "version licences source") { "Version ${BuildConfig.VERSION_NAME}" })),
)
