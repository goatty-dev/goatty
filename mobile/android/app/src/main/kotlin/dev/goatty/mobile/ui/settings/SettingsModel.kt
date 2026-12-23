package dev.goatty.mobile.ui.settings

import androidx.annotation.DrawableRes
import dev.goatty.mobile.BuildConfig
import dev.goatty.mobile.R
import dev.goatty.mobile.core.ConfirmPaste
import dev.goatty.mobile.core.AppLock
import dev.goatty.mobile.core.CloseBusy
import dev.goatty.mobile.core.DataSaver
import dev.goatty.mobile.core.KeepAlive
import dev.goatty.mobile.core.NotifyRule
import dev.goatty.mobile.core.ResumeWithin
import dev.goatty.mobile.core.SizeOnOpen
import dev.goatty.mobile.core.TabLook
import dev.goatty.mobile.core.TabMark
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
    TABS("Tabs and panes", R.drawable.ic_columns_2, "Tab bar, terminal size, start"),
    TOUCH("Touch and screen", R.drawable.ic_hand, "Taps, gestures, volume keys"),
    CLIPBOARD("Copy and paste", R.drawable.ic_clipboard_paste, "Selecting, safe pasting"),
    MOUSE("Mouse and trackpad", R.drawable.ic_mouse_pointer, "Scrolling, clicks"),
    NOTIFICATIONS("Notifications", R.drawable.ic_bell, "Agents and programs"),
    DATA("Data and background", R.drawable.ic_activity, "Cellular, staying connected"),
    SECURITY("Security and privacy", R.drawable.ic_shield, "App lock, screenshots"),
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
            TABS -> listOf(
                section(
                    "When goatty opens",
                    Pick(
                        "Go back to where I was",
                        listOf(
                            Choice(ResumeWithin.NEVER, "Never", "Always start at Home"), Choice(ResumeWithin.HOUR, "Within an hour"), Choice(ResumeWithin.HALF_DAY, "Within 12 hours"),
                            Choice(ResumeWithin.DAY, "Within a day"), Choice(ResumeWithin.ALWAYS, "Always"),
                        ),
                        "resume start launch workspace home", get = { it.resume },
                    ) { copy(resume = it) },
                ),
                section(
                    "Terminal size",
                    Pick(
                        "When a computer shows it too",
                        listOf(Choice(SizeOnOpen.WATCH, "Leave its size", "Until I type or fit it to the phone"), Choice(SizeOnOpen.TAKE, "Fit to this phone", "The other window changes too")),
                        "resize watch take desktop columns", get = { it.sizeOnOpen },
                    ) { copy(sizeOnOpen = it) },
                    Pick(
                        "Smallest width", listOf(Choice(0u, "Off"), Choice(80u, "80"), Choice(100u, "100"), Choice(120u, "120")),
                        "minimum columns wide pan scroll sideways", true, { it.minColumns },
                    ) { copy(minColumns = it) },
                ),
                section(
                    "Tab bar",
                    Pick("Style", listOf(Choice(TabLook.MODERN, "Roomy"), Choice(TabLook.COMPACT, "Compact"), Choice(TabLook.SIDEBAR, "Sidebar", "On wide screens")), "tabs look sidebar vertical", get = { it.tabLook }) { copy(tabLook = it) },
                    Toggle("Hide it with a single tab", words = "tabs", get = { it.hideSingleTab }) { copy(hideSingleTab = it) },
                    Toggle("Program icons", words = "tabs logo", get = { it.tabIcons }) { copy(tabIcons = it) },
                ),
                section(
                    "Marks on tabs",
                    Pick(
                        "News in other tabs", listOf(Choice(TabMark.FINISHED, "When a command finishes"), Choice(TabMark.OUTPUT, "On any output"), Choice(TabMark.OFF, "Never")),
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
                        "While a program is running", listOf(Choice(CloseBusy.ASK, "Ask"), Choice(CloseBusy.DETACH, "Keep it running", "Find it again at Home"), Choice(CloseBusy.CLOSE, "End it")),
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
                            "While I use goatty", listOf(Choice(NotifyRule.ALWAYS, "Always"), Choice(NotifyRule.BACKGROUND, "When its tab isn't on screen"), Choice(NotifyRule.NEVER, "Never")),
                            "in-app toast banner", get = { if (it.notifyInApp == NotifyRule.UNFOCUSED) NotifyRule.NEVER else it.notifyInApp },
                        ) { copy(notifyInApp = it) },
                    ),
                    section(
                        "Lock screen",
                        Toggle("Show what they say", "Otherwise only that there's something", "private hidden text", { it.lockScreenText }) { copy(lockScreenText = it) },
                    ),
                )
            }
            DATA -> listOf(
                section(
                    "Data",
                    Pick(
                        "Save data", listOf(Choice(DataSaver.AUTO, "On cellular", "And other metered networks"), Choice(DataSaver.ON, "Always"), Choice(DataSaver.OFF, "Never")),
                        "cellular mobile metered saver traffic", get = { it.dataSaver },
                    ) { copy(dataSaver = it) },
                ),
                section(
                    "In the background",
                    Pick(
                        "Stay connected for",
                        listOf(
                            Choice(KeepAlive.QUARTER_HOUR, "15 minutes"), Choice(KeepAlive.HOUR, "1 hour"), Choice(KeepAlive.FOUR_HOURS, "4 hours"),
                            Choice(KeepAlive.ALWAYS, "Until I disconnect", "Uses more battery"),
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
                            Choice(AppLock.OFF, "Never"), Choice(AppLock.ON_OPEN, "Whenever I leave it"), Choice(AppLock.AFTER_MINUTE, "After 1 minute"),
                            Choice(AppLock.AFTER_FIVE, "After 5 minutes"), Choice(AppLock.AFTER_FIFTEEN, "After 15 minutes"),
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
                    Toggle("Swipe between tabs", words = "sessions gesture", get = { it.swipeSessions }) { copy(swipeSessions = it) },
                    Toggle("Swipe between panes", "Then on to the next tab", "splits gesture", { it.swipePanes }) { copy(swipePanes = it) },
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
    Shelf("Terminal", listOf(SettingsPage.APPEARANCE, SettingsPage.TABS, SettingsPage.TOUCH, SettingsPage.CLIPBOARD)),
    Shelf("Input", listOf(SettingsPage.KEYBOARD, SettingsPage.KEY_BAR, SettingsPage.COMPOSER, SettingsPage.MOUSE)),
    Shelf("Connections", listOf(SettingsPage.NOTIFICATIONS, SettingsPage.DATA), listOf(Link("SSH keys", R.drawable.ic_key_round, Screen.Keys, "login identity") { "Sign in without passwords" })),
    Shelf("goatty", listOf(SettingsPage.SECURITY, SettingsPage.TROUBLESHOOTING), listOf(Link("About", R.drawable.ic_info, Screen.About, "version licences source") { "Version ${BuildConfig.VERSION_NAME}" })),
)
