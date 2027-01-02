package dev.goatty.mobile.ui.settings

import androidx.annotation.DrawableRes
import androidx.compose.runtime.getValue
import dev.goatty.mobile.BuildConfig
import dev.goatty.mobile.R
import dev.goatty.mobile.core.AppLock
import dev.goatty.mobile.core.CloseBusy
import dev.goatty.mobile.core.ConfirmPaste
import dev.goatty.mobile.core.CtrlBackspaceSends
import dev.goatty.mobile.core.Cursor
import dev.goatty.mobile.core.DataSaver
import dev.goatty.mobile.core.FontFiles
import dev.goatty.mobile.core.InputMode
import dev.goatty.mobile.core.KeepAlive
import dev.goatty.mobile.core.LinkMouse
import dev.goatty.mobile.core.LinkTap
import dev.goatty.mobile.core.MenuClick
import dev.goatty.mobile.core.NotifyRule
import dev.goatty.mobile.core.Prediction
import dev.goatty.mobile.core.ProgramClipboard
import dev.goatty.mobile.core.ResumeWithin
import dev.goatty.mobile.core.Settings
import dev.goatty.mobile.core.SizeOnOpen
import dev.goatty.mobile.core.TabLook
import dev.goatty.mobile.core.TabMark
import dev.goatty.mobile.ui.Ask
import dev.goatty.mobile.ui.Lock
import dev.goatty.mobile.ui.Option
import dev.goatty.mobile.ui.Screen
import kotlin.math.roundToInt

/*
 * All settings as data. The pages are drawn from this list by one piece of
 * code, so spacing, separators and sliders are the same everywhere, and the
 * search (docs/architecture.md, "Settings") only has to look through it.
 */

/** One setting of an [S]. [words]: what else someone might call it, for the search. */
sealed interface Setting<S> {
    val title: String
    val words: String
}

class Toggle<S>(
    override val title: String,
    val detail: String? = null,
    override val words: String = "",
    val get: (S) -> Boolean,
    val set: S.(Boolean) -> S,
) : Setting<S>

class Pick<S, T>(
    override val title: String,
    val choices: List<Option<T>>,
    override val words: String = "",
    /** Short enough to show all choices next to each other. */
    val inline: Boolean = false,
    /** What a value is called that isn't among [choices]. */
    val other: (T) -> String = { it.toString() },
    val get: (S) -> T,
    val set: S.(T) -> S,
) : Setting<S>

class Amount<S>(
    override val title: String,
    val range: ClosedFloatingPointRange<Float>,
    val step: Float,
    override val words: String = "",
    val show: (Float) -> String = ::plain,
    val get: (S) -> Float,
    val set: S.(Float) -> S,
) : Setting<S>

/** One of a few, or something the user types. */
class Words<S>(
    override val title: String,
    val choices: List<Option<String?>>,
    val ask: String,
    val placeholder: String,
    override val words: String = "",
    val get: (S) -> String?,
    val set: S.(String?) -> S,
) : Setting<S>

/** Several texts, changed below the title. */
class Texts<S>(
    override val title: String,
    val detail: String,
    val add: String,
    val placeholder: String,
    override val words: String = "",
    val get: (S) -> List<String>,
    val set: S.(List<String>) -> S,
) : Setting<S>

/** Leads to a page of its own. */
class Link<S>(
    override val title: String,
    @param:DrawableRes val icon: Int,
    val to: Screen,
    override val words: String = "",
    val now: (S) -> String? = { null },
) : Setting<S>

/** Does something at once. */
class Act<S>(override val title: String, val detail: String?, @param:DrawableRes val icon: Int, val what: Deed, override val words: String = "") : Setting<S>

enum class Deed { FORGET_COMPOSER }

class Section<S>(val title: String?, val settings: List<Setting<S>>)

private fun section(title: String?, vararg settings: Setting<Settings>) = Section(title, settings.toList())

fun plain(v: Float) = "%.1f".format(java.util.Locale.ROOT, v).removeSuffix(".0")

enum class SettingsPage(val title: String, @param:DrawableRes val icon: Int, val summary: String) {
    APPEARANCE("Appearance", R.drawable.ic_palette, "Theme, font, text size, cursor"),
    KEYBOARD("Keyboard", R.drawable.ic_keyboard, "Typing, shortcuts, composer"),
    KEY_BAR("Key bar", R.drawable.ic_command, "Keys, height, vibration"),
    TOUCH("Touch and mouse", R.drawable.ic_hand, "Taps, gestures, scrolling"),
    CLIPBOARD("Copy and paste", R.drawable.ic_clipboard_paste, "Selecting, safe pasting"),
    TABS("Tabs and panes", R.drawable.ic_columns_2, "Tab bar, terminal size, start"),
    NOTIFICATIONS("Notifications", R.drawable.ic_bell, "Agents and programs"),
    HOST_LIST("Host list", R.drawable.ic_server, "Computers with several connections"),
    DATA("Data and background", R.drawable.ic_activity, "Cellular, staying connected"),
    SECURITY("Security and privacy", R.drawable.ic_shield, "App lock, screenshots"),
    TROUBLESHOOTING("Troubleshooting", R.drawable.ic_stethoscope, "Shell check, problems"),
    ;

    val sections: List<Section<Settings>> by lazy { made() }

    private fun made(): List<Section<Settings>> =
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
                    Pick("Shape", listOf(Option(Cursor.BLOCK, "Block"), Option(Cursor.BAR, "Bar"), Option(Cursor.UNDERLINE, "Underline")), "cursor caret", true, get = { it.cursor }) { copy(cursor = it) },
                    Toggle("Blink", words = "cursor", get = { it.cursorBlink }) { copy(cursorBlink = it) },
                ),
            )
            KEYBOARD -> listOf(
                section(
                    "On-screen keyboard",
                    Pick(
                        "Typing",
                        listOf(
                            Option(InputMode.DIRECT, "Keys", "Every key goes to the terminal at once"),
                            Option(InputMode.COMPOSING, "Words", "With suggestions and swiping, for every language"),
                            Option(InputMode.COMPOSER, "Composer", "A text field, sent as a whole"),
                        ),
                        "input mode ime autocorrect swipe", get = { it.inputMode },
                    ) { copy(inputMode = it) },
                    Toggle(
                        "Incognito keyboard", "Learns nothing, hides Gboard's clipboard", "private gboard clipboard history paste learn password",
                        { it.incognitoKeyboard },
                    ) { copy(incognitoKeyboard = it) },
                    Pick(
                        "Show typed text early",
                        listOf(
                            Option(Prediction.AUTO, "On slow connections"),
                            Option(Prediction.ALWAYS, "Always"),
                            Option(Prediction.NEVER, "Never", "Only what the host has answered"),
                        ),
                        "prediction local echo latency lag", get = { it.prediction },
                    ) { copy(prediction = it) },
                ),
                section(
                    "Composer",
                    Toggle("Press Enter after sending", "Runs the command at once", "send", { it.composerEnter }) { copy(composerEnter = it) },
                    Toggle("Open for coding agents", "When one is in front", "claude codex ai", { it.composerForAgents }) { copy(composerForAgents = it) },
                    Act("Forget sent texts", "Empties the composer's history", R.drawable.ic_trash, Deed.FORGET_COMPOSER, "history clear privacy"),
                ),
                section(
                    "With a real keyboard",
                    Link("Shortcuts", R.drawable.ic_command, Screen.Shortcuts, "keybindings hotkeys keys ctrl alt shift bluetooth hardware") { "The same as on your computer" },
                    Pick(
                        "Ctrl+Backspace sends", listOf(Option(CtrlBackspaceSends.ESC_BACKSPACE, "Esc, Backspace"), Option(CtrlBackspaceSends.CTRL_W, "Ctrl+W"), Option(CtrlBackspaceSends.CTRL_H, "Ctrl+H")),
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
            TABS -> listOf(
                section(
                    "When goatty opens",
                    Pick(
                        "Go back to where I was",
                        listOf(
                            Option(ResumeWithin.NEVER, "Never", "Always start at Home"), Option(ResumeWithin.HOUR, "Within an hour"), Option(ResumeWithin.HALF_DAY, "Within 12 hours"),
                            Option(ResumeWithin.DAY, "Within a day"), Option(ResumeWithin.ALWAYS, "Always"),
                        ),
                        "resume start launch workspace home", get = { it.resume },
                    ) { copy(resume = it) },
                ),
                section(
                    "Terminal size",
                    Pick(
                        "When a computer shows it too",
                        listOf(Option(SizeOnOpen.WATCH, "Leave its size", "Until I type or fit it to the phone"), Option(SizeOnOpen.TAKE, "Fit to this phone", "The other window changes too")),
                        "resize watch take desktop columns", get = { it.sizeOnOpen },
                    ) { copy(sizeOnOpen = it) },
                    Pick(
                        "Smallest width", listOf(Option(0u, "Off"), Option(80u, "80"), Option(100u, "100"), Option(120u, "120")),
                        "minimum columns wide pan scroll sideways", true, get = { it.minColumns },
                    ) { copy(minColumns = it) },
                ),
                section(
                    "Tab bar",
                    Pick("Style", listOf(Option(TabLook.MODERN, "Roomy"), Option(TabLook.COMPACT, "Compact"), Option(TabLook.SIDEBAR, "Sidebar", "On wide screens")), "tabs look sidebar vertical", get = { it.tabLook }) { copy(tabLook = it) },
                    Toggle("Hide it with a single tab", words = "tabs", get = { it.hideSingleTab }) { copy(hideSingleTab = it) },
                    Toggle("Program icons", words = "tabs logo", get = { it.tabIcons }) { copy(tabIcons = it) },
                ),
                section(
                    "Marks on tabs",
                    Pick(
                        "News in other tabs", listOf(Option(TabMark.FINISHED, "When a command finishes"), Option(TabMark.OUTPUT, "On any output"), Option(TabMark.OFF, "Never")),
                        "activity dot mark", get = { it.markActivity },
                    ) { copy(markActivity = it) },
                    Toggle("Bell", words = "tab mark alert", get = { it.markBell }) { copy(markBell = it) },
                ),
                section(
                    "Panes",
                    Amount("Dim the others", 0f..60f, 5f, "inactive fade focus", { "${it.roundToInt()} %" }, { it.dimInactive.toFloat() }) { copy(dimInactive = it.roundToInt().toUInt()) },
                    Amount("Floating pane width", 20f..100f, 5f, "size", { "${it.roundToInt()} %" }, { it.floatingWidth.toFloat() }) { copy(floatingWidth = it.roundToInt().toUInt()) },
                    Amount("Floating pane height", 20f..100f, 5f, "size", { "${it.roundToInt()} %" }, { it.floatingHeight.toFloat() }) { copy(floatingHeight = it.roundToInt().toUInt()) },
                ),
                section(
                    "Closing",
                    Pick(
                        "While a program is running", listOf(Option(CloseBusy.ASK, "Ask"), Option(CloseBusy.DETACH, "Keep it running", "Find it again at Home"), Option(CloseBusy.CLOSE, "End it")),
                        "close tab busy detach confirm", get = { it.closeBusy },
                    ) { copy(closeBusy = it) },
                ),
            )
            NOTIFICATIONS -> {
                listOf(
                    section(
                        "Tell me when",
                        Toggle("An agent needs me", words = "claude codex question permission waiting", get = { it.notifyWaiting }) { copy(notifyWaiting = it) },
                        Toggle("An agent is done", words = "claude codex finished", get = { it.notifyDone }) { copy(notifyDone = it) },
                        Toggle("A program sends a notification", words = "osc 9 777 bell", get = { it.notifyPrograms }) { copy(notifyPrograms = it) },
                    ),
                    section(
                        "Where",
                        // Outside of the app all of goatty's rules but one come to the same.
                        Toggle("While I use other apps", "As notifications of this phone", "system android push background closed", { it.notifySystem != NotifyRule.NEVER }) { copy(notifySystem = if (it) NotifyRule.ALWAYS else NotifyRule.NEVER) },
                        Pick(
                            "While I use goatty", listOf(Option(NotifyRule.ALWAYS, "Always"), Option(NotifyRule.BACKGROUND, "When its tab isn't on screen"), Option(NotifyRule.NEVER, "Never")),
                            "in-app toast banner", get = { if (it.notifyInApp == NotifyRule.UNFOCUSED) NotifyRule.NEVER else it.notifyInApp },
                        ) { copy(notifyInApp = it) },
                    ),
                    section(
                        "Lock screen",
                        Toggle("Show what they say", "Otherwise only that there's something", "private hidden text", { it.lockScreenText }) { copy(lockScreenText = it) },
                    ),
                )
            }
            HOST_LIST -> listOf(
                section(
                    "Hosts",
                    Toggle(
                        "Show each computer once", "Uses whichever of its connections works",
                        "merge duplicate connection fallback tailscale ssh", { it.mergeWays },
                    ) { copy(mergeWays = it) },
                ),
            )
            DATA -> listOf(
                section(
                    "Data",
                    Pick(
                        "Save data", listOf(Option(DataSaver.AUTO, "On cellular", "And other metered networks"), Option(DataSaver.ON, "Always"), Option(DataSaver.OFF, "Never")),
                        "cellular mobile metered saver traffic", get = { it.dataSaver },
                    ) { copy(dataSaver = it) },
                ),
                section(
                    "In the background",
                    Pick(
                        "Stay connected for",
                        listOf(
                            Option(KeepAlive.QUARTER_HOUR, "15 minutes"), Option(KeepAlive.HOUR, "1 hour"), Option(KeepAlive.FOUR_HOURS, "4 hours"),
                            Option(KeepAlive.ALWAYS, "Until I disconnect", "Uses more battery"),
                        ),
                        "battery service keep alive timeout", get = { it.keepAlive },
                    ) { copy(keepAlive = it) },
                ),
            )
            SECURITY -> listOf(
                section(
                    null,
                    Pick(
                        "Lock goatty",
                        listOf(
                            Option(AppLock.OFF, "Never"), Option(AppLock.ON_OPEN, "Whenever I leave it"), Option(AppLock.AFTER_MINUTE, "After 1 minute"),
                            Option(AppLock.AFTER_FIVE, "After 5 minutes"), Option(AppLock.AFTER_FIFTEEN, "After 15 minutes"),
                        ),
                        "app lock fingerprint face biometric pin", get = { it.appLock },
                    ) { copy(appLock = it) },
                ),
                section(
                    "Screen",
                    Toggle("Hide it in the app switcher", words = "recent apps preview", get = { it.hideInSwitcher }) { copy(hideInSwitcher = it) },
                    Toggle("Block screenshots", "Screen sharing shows nothing either", "recording capture", { it.blockScreenshots }) { copy(blockScreenshots = it) },
                ),
            )
            TOUCH -> listOf(
                section(
                    "Taps",
                    Pick(
                        "Tap on a link", listOf(Option(LinkTap.ASK, "Show where it goes"), Option(LinkTap.OPEN, "Open web pages at once"), Option(LinkTap.OFF, "Nothing")),
                        "url open", get = { it.linkTap },
                    ) { copy(linkTap = it) },
                    Pick(
                        "Two-finger tap",
                        listOf(
                            Option(MenuClick.MENU, "Terminal menu", "Programs that use the mouse get the click"),
                            Option(MenuClick.ALWAYS, "Terminal menu, always"),
                            Option(MenuClick.PASTE, "Copy or paste"),
                            Option(MenuClick.OFF, "Nothing"),
                        ),
                        "right click context menu", get = { it.menuClick },
                    ) { copy(menuClick = it) },
                ),
                section(
                    "Gestures",
                    Toggle("Pinch to change the text size", words = "zoom", get = { it.pinchZoom }) { copy(pinchZoom = it) },
                    Toggle("Swipe between tabs", words = "sessions gesture", get = { it.swipeSessions }) { copy(swipeSessions = it) },
                    Toggle("Swipe between panes", "Then on to the next tab", "splits gesture", { it.swipePanes }) { copy(swipePanes = it) },
                ),
                section(
                    "Phone",
                    Toggle("Volume keys change the text size", words = "buttons zoom", get = { it.volumeKeysResize }) { copy(volumeKeysResize = it) },
                    Toggle("Keep the screen on", "While a terminal is open", "sleep timeout awake", { it.keepScreenOn }) { copy(keepScreenOn = it) },
                ),
                section(
                    "Mouse and trackpad",
                    Amount("Lines per wheel step", 1f..20f, 1f, "scroll speed", get = { it.scrollLines.toFloat() }) { copy(scrollLines = it.roundToInt().toUInt()) },
                    Amount("Trackpad speed", 25f..400f, 25f, "touchpad scroll", { "${it.roundToInt()} %" }, { it.touchpadSpeed.toFloat() }) { copy(touchpadSpeed = it.roundToInt().toUInt()) },
                    Pick("Open links with", listOf(Option(LinkMouse.CTRL_CLICK, "Ctrl+click"), Option(LinkMouse.CLICK, "Click"), Option(LinkMouse.OFF, "Nothing")), "url", true, get = { it.linkMouse }) { copy(linkMouse = it) },
                    Toggle("Middle click pastes", words = "primary selection", get = { it.middleClickPastes }) { copy(middleClickPastes = it) },
                ),
            )
            CLIPBOARD -> listOf(
                section(
                    "Copy",
                    Toggle("Copy when selecting", words = "auto selection", get = { it.autoCopy }) { copy(autoCopy = it) },
                    Toggle("Unselect after copying", words = "clear selection", get = { it.clearAfterCopy }) { copy(clearAfterCopy = it) },
                    Pick(
                        "Programs may copy", listOf(Option(ProgramClipboard.NOTIFY, "Yes, and tell me"), Option(ProgramClipboard.QUIET, "Yes"), Option(ProgramClipboard.DENY, "No")),
                        "osc 52 clipboard access", get = { it.programClipboard },
                    ) { copy(programClipboard = it) },
                ),
                section(
                    "Paste",
                    Pick(
                        "Ask before pasting",
                        listOf(
                            Option(ConfirmPaste.SUSPICIOUS, "When it looks risky", "Commands and hidden characters"),
                            Option(ConfirmPaste.MULTILINE, "Also for several lines"),
                            Option(ConfirmPaste.NEVER, "Never"),
                        ),
                        "confirm warning safety multiline", get = { it.confirmPaste },
                    ) { copy(confirmPaste = it) },
                ),
            )
            TROUBLESHOOTING -> listOf(
                section(
                    "Shell",
                    Link("Shell check", R.drawable.ic_stethoscope, Screen.Health, "doctor status startup time slow problems") { "What is set up, and how fast it starts" },
                    Link("Earlier versions", R.drawable.ic_history, Screen.Versions, "rollback undo generations restore") { "Go back to how the shell was" },
                ),
                section("Terminal", Toggle("Show drawing times", "Over the terminal", "stats fps debug performance latency", { it.showStats }) { copy(showStats = it) }),
            )
        }
}

/** A place among the settings that isn't a list of the app's own. */
class Place(val title: String, @param:DrawableRes val icon: Int, val summary: String, val to: Screen, /** For the search. */ val words: String = "")

val SettingsPage.place get() = Place(title, icon, summary, Screen.SettingsOf(this))
val ShellPage.place get() = Place(title, icon, summary, Screen.ShellOf(this))

/** What the settings start with: goatty's groups on a computer, with what a phone has besides. */
class Shelf(val title: String, val places: List<Place>)

val SHELVES = listOf(
    Shelf("Look", listOf(SettingsPage.APPEARANCE.place, Place("Prompt", R.drawable.ic_terminal, "What stands before commands", Screen.Prompt, "starship ps1 look powerline segments"))),
    Shelf(
        "Behavior",
        listOf(SettingsPage.KEYBOARD, SettingsPage.KEY_BAR, SettingsPage.TOUCH, SettingsPage.CLIPBOARD, SettingsPage.TABS, SettingsPage.NOTIFICATIONS).map { it.place },
    ),
    Shelf(
        "Shell",
        ShellPage.entries.map { it.place } + Place("Plugins", R.drawable.ic_puzzle, "Suggestions, colors, tools", Screen.Plugins, "extensions addons install registry"),
    ),
    Shelf(
        "Commands",
        listOf(
            Place("Snippets", R.drawable.ic_braces, "Commands with blanks to fill in", Screen.Snippets, "templates insert"),
            Place("Aliases", R.drawable.ic_tag, "Short names for commands", Screen.Aliases, "shortcut suffix open files with"),
            Place("Expansions", R.drawable.ic_replace, "Words that turn into commands", Screen.Expansions, "abbreviations expand as you type"),
            Place("Custom commands", R.drawable.ic_play, "For the search and the key bar", Screen.Commands, "run program palette"),
        ),
    ),
    Shelf("Connections", listOf(Place("Sync", R.drawable.ic_arrow_left_right, "One shell setup for all hosts", Screen.Sync, "shared config same settings share trust devices conflicts other computers machines everywhere"), Place("SSH keys", R.drawable.ic_key_round, "Sign in without passwords", Screen.Keys, "login identity"), SettingsPage.HOST_LIST.place, SettingsPage.DATA.place)),
    Shelf(
        "goatty",
        listOf(
            SettingsPage.SECURITY.place, SettingsPage.TROUBLESHOOTING.place,
            Place("Backup", R.drawable.ic_archive, "Save, restore, copy from a computer", Screen.Backup, "export import profile reset"),
            Place("About", R.drawable.ic_info, "Version ${BuildConfig.VERSION_NAME}", Screen.About, "version licences source"),
        ),
    ),
)
