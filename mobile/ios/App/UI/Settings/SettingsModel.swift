import SwiftUI

// All settings as data. The pages are drawn from this list by one piece of
// code, so spacing, separators and sliders are the same everywhere, and the
// search (docs/architecture.md, "Settings") only has to look through it.

/// What a setting's row works with, see `Sections`.
struct SettingUse<S> {
    let s: S
    let onGo: (Screen) -> Void
    let onChange: (@escaping (inout S) -> Void) -> Void
    let onTry: (S) -> Void
    let onDeed: (Deed) -> Void
    let now: (LinkSetting<S>) -> String?
}

/// One setting of an `S`. `words`: what else someone might call it, for the search.
class Setting<S> {
    let title: String
    let words: String

    init(_ title: String, words: String) {
        self.title = title
        self.words = words
    }

    /// Its row. Every kind has its own.
    @MainActor func row(_ use: SettingUse<S>) -> AnyView { AnyView(EmptyView()) }
}

final class ToggleSetting<S>: Setting<S> {
    let detail: String?
    let get: (S) -> Bool
    let set: (inout S, Bool) -> Void

    init(_ title: String, _ detail: String? = nil, words: String = "", get: @escaping (S) -> Bool, set: @escaping (inout S, Bool) -> Void) {
        self.detail = detail
        self.get = get
        self.set = set
        super.init(title, words: words)
    }

    convenience init(_ title: String, _ detail: String? = nil, words: String = "", at path: WritableKeyPath<S, Bool>) {
        self.init(title, detail, words: words, get: { $0[keyPath: path] }, set: { $0[keyPath: path] = $1 })
    }

    @MainActor override func row(_ use: SettingUse<S>) -> AnyView {
        AnyView(SwitchItem(title, detail, on: get(use.s)) { on in use.onChange { self.set(&$0, on) } })
    }
}

final class PickSetting<S, T: Equatable>: Setting<S> {
    let choices: [Option<T>]
    /// Short enough to show all choices next to each other.
    let inline: Bool
    /// What a value is called that isn't among `choices`.
    let other: (T) -> String
    let get: (S) -> T
    let set: (inout S, T) -> Void

    init(_ title: String, _ choices: [Option<T>], words: String = "", inline: Bool = false, other: @escaping (T) -> String = { "\($0)" }, get: @escaping (S) -> T, set: @escaping (inout S, T) -> Void) {
        self.choices = choices
        self.inline = inline
        self.other = other
        self.get = get
        self.set = set
        super.init(title, words: words)
    }

    convenience init(_ title: String, _ choices: [Option<T>], words: String = "", inline: Bool = false, other: @escaping (T) -> String = { "\($0)" }, at path: WritableKeyPath<S, T>) {
        self.init(title, choices, words: words, inline: inline, other: other, get: { $0[keyPath: path] }, set: { $0[keyPath: path] = $1 })
    }

    @MainActor override func row(_ use: SettingUse<S>) -> AnyView { AnyView(PickRow(x: self, use: use)) }
}

final class AmountSetting<S>: Setting<S> {
    let range: ClosedRange<Float>
    let step: Float
    let show: (Float) -> String
    let get: (S) -> Float
    let set: (inout S, Float) -> Void

    init(_ title: String, _ range: ClosedRange<Float>, step: Float, words: String = "", show: @escaping (Float) -> String = { plain($0) }, get: @escaping (S) -> Float, set: @escaping (inout S, Float) -> Void) {
        self.range = range
        self.step = step
        self.show = show
        self.get = get
        self.set = set
        super.init(title, words: words)
    }

    convenience init(_ title: String, _ range: ClosedRange<Float>, step: Float, words: String = "", show: @escaping (Float) -> String = { plain($0) }, at path: WritableKeyPath<S, Float>) {
        self.init(title, range, step: step, words: words, show: show, get: { $0[keyPath: path] }, set: { $0[keyPath: path] = $1 })
    }

    /// Of a whole number.
    convenience init(_ title: String, _ range: ClosedRange<Float>, step: Float, words: String = "", show: @escaping (Float) -> String = { plain($0) }, whole path: WritableKeyPath<S, UInt32>) {
        self.init(title, range, step: step, words: words, show: show, get: { Float($0[keyPath: path]) }, set: { $0[keyPath: path] = UInt32(max(0, $1.rounded())) })
    }

    @MainActor override func row(_ use: SettingUse<S>) -> AnyView {
        AnyView(AmountRow(
            title: title, range: range, step: step, show: show, value: get(use.s),
            onTry: { v in
                var s = use.s
                self.set(&s, v)
                use.onTry(s)
            },
            onChange: { v in use.onChange { self.set(&$0, v) } }
        ))
    }
}

/// One of a few, or something the user types.
final class WordsSetting<S>: Setting<S> {
    let choices: [Option<String?>]
    let ask: String
    let placeholder: String
    let get: (S) -> String?
    let set: (inout S, String?) -> Void

    init(_ title: String, _ choices: [Option<String?>], ask: String, placeholder: String, words: String = "", at path: WritableKeyPath<S, String?>) {
        self.choices = choices
        self.ask = ask
        self.placeholder = placeholder
        get = { $0[keyPath: path] }
        set = { $0[keyPath: path] = $1 }
        super.init(title, words: words)
    }

    @MainActor override func row(_ use: SettingUse<S>) -> AnyView { AnyView(WordsRow(x: self, use: use)) }
}

/// Several texts, changed below the title.
final class TextsSetting<S>: Setting<S> {
    let detail: String
    let add: String
    let placeholder: String
    let get: (S) -> [String]
    let set: (inout S, [String]) -> Void

    init(_ title: String, _ detail: String, add: String, placeholder: String, words: String = "", at path: WritableKeyPath<S, [String]>) {
        self.detail = detail
        self.add = add
        self.placeholder = placeholder
        get = { $0[keyPath: path] }
        set = { $0[keyPath: path] = $1 }
        super.init(title, words: words)
    }

    @MainActor override func row(_ use: SettingUse<S>) -> AnyView {
        AnyView(TextsRow(title: title, detail: detail, add: add, placeholder: placeholder, now: get(use.s)) { v in use.onChange { self.set(&$0, v) } })
    }
}

/// Leads to a page of its own.
final class LinkSetting<S>: Setting<S> {
    let icon: Icon
    let to: Screen
    let now: (S) -> String?

    init(_ title: String, _ icon: Icon, _ to: Screen, words: String = "", now: @escaping (S) -> String? = { _ in nil }) {
        self.icon = icon
        self.to = to
        self.now = now
        super.init(title, words: words)
    }

    @MainActor override func row(_ use: SettingUse<S>) -> AnyView {
        AnyView(Item(title, use.now(self), icon: icon, onClick: { use.onGo(self.to) }).trailing { Leads() })
    }
}

/// Does something at once.
final class DeedSetting<S>: Setting<S> {
    let detail: String?
    let icon: Icon
    let what: Deed

    init(_ title: String, _ detail: String?, icon: Icon, what: Deed, words: String = "") {
        self.detail = detail
        self.icon = icon
        self.what = what
        super.init(title, words: words)
    }

    @MainActor override func row(_ use: SettingUse<S>) -> AnyView {
        AnyView(Item(title, detail, icon: icon, onClick: { use.onDeed(self.what) }))
    }
}

enum Deed { case forgetComposer }

struct SettingsSection<S> {
    let title: String?
    let settings: [Setting<S>]

    init(title: String?, settings: [Setting<S>]) {
        self.title = title
        self.settings = settings
    }

    init(_ title: String?, _ settings: [Setting<S>]) { self.init(title: title, settings: settings) }
}

func plain(_ v: Float) -> String {
    let text = String(format: "%.1f", v)
    return text.hasSuffix(".0") ? String(text.dropLast(2)) : text
}

private func percent(_ v: Float) -> String { "\(Int(v.rounded())) %" }

// ---- appearance ----

private let themeAndFont: [Setting<Settings>] = [
    LinkSetting<Settings>("Theme", .palette, .themes, words: "color dark light mode"),
    LinkSetting<Settings>("Font", .caseSensitive, .fonts, words: "typeface nerd icons fallback", now: { s in s.font.map { FontFiles.label($0) } ?? "JetBrains Mono" }),
]

private let textLook: [Setting<Settings>] = [
    AmountSetting<Settings>("Text size", 6...32, step: 1, words: "font zoom", at: \.fontSize),
    AmountSetting<Settings>("Line height", 1...2, step: 0.05, words: "spacing", show: { String(format: "%.2f", $0) }, at: \.lineHeight),
    AmountSetting<Settings>("Space around the text", 0...48, step: 2, words: "padding margin", at: \.padding),
    ToggleSetting<Settings>("Ligatures", "Joins signs like != if the font can", words: "font", at: \.ligatures),
]

private let cursorShapes: [Option<Cursor>] = [Option(.block, "Block"), Option(.bar, "Bar"), Option(.underline, "Underline")]

private let cursorLook: [Setting<Settings>] = [
    PickSetting<Settings, Cursor>("Shape", cursorShapes, words: "cursor caret", inline: true, at: \.cursor),
    ToggleSetting<Settings>("Blink", words: "cursor", at: \.cursorBlink),
]

private let appearancePage: [SettingsSection<Settings>] = [
    SettingsSection(nil, themeAndFont),
    SettingsSection("Text", textLook),
    SettingsSection("Cursor", cursorLook),
]

// ---- keyboard ----

private let inputModes: [Option<InputMode>] = [
    Option(.direct, "Keys", "Every key goes to the terminal at once"),
    Option(.composing, "Words", "With suggestions and swiping, for every language"),
    Option(.composer, "Composer", "A text field, sent as a whole"),
]

private let predictions: [Option<Prediction>] = [
    Option(.auto, "On slow connections"),
    Option(.always, "Always"),
    Option(.never, "Never", "Only what the host has answered"),
]

private let onScreenKeyboard: [Setting<Settings>] = [
    PickSetting<Settings, InputMode>("Typing", inputModes, words: "input mode ime autocorrect swipe", at: \.inputMode),
    PickSetting<Settings, Prediction>("Show typed text early", predictions, words: "prediction local echo latency lag", at: \.prediction),
]

private let composerSettings: [Setting<Settings>] = [
    ToggleSetting<Settings>("Press Enter after sending", "Runs the command at once", words: "send", at: \.composerEnter),
    ToggleSetting<Settings>("Open for coding agents", "When one is in front", words: "claude codex ai", at: \.composerForAgents),
    DeedSetting<Settings>("Forget sent texts", "Empties the composer's history", icon: .trash, what: .forgetComposer, words: "history clear privacy"),
]

private let ctrlBackspaceChoices: [Option<CtrlBackspaceSends>] = [Option(.escBackspace, "Esc, Backspace"), Option(.ctrlW, "Ctrl+W"), Option(.ctrlH, "Ctrl+H")]

private let realKeyboard: [Setting<Settings>] = [
    LinkSetting<Settings>("Shortcuts", .command, .shortcuts, words: "keybindings hotkeys keys ctrl alt shift bluetooth hardware", now: { _ in "The same as on your computer" }),
    PickSetting<Settings, CtrlBackspaceSends>("Ctrl+Backspace sends", ctrlBackspaceChoices, words: "delete word", at: \.ctrlBackspace),
    ToggleSetting<Settings>("Ctrl+Delete sends Alt+D", words: "delete word", at: \.ctrlDeleteAltD),
]

private let keyboardPage: [SettingsSection<Settings>] = [
    SettingsSection("On-screen keyboard", onScreenKeyboard),
    SettingsSection("Composer", composerSettings),
    SettingsSection("With a real keyboard", realKeyboard),
]

// ---- key bar ----

private let barKeys: [Setting<Settings>] = [
    LinkSetting<Settings>("Keys and rows", .command, .keyBar, words: "layout edit extra keys programs", now: { _ in "Choose what is in the bar" }),
]

private let barFeel: [Setting<Settings>] = [
    ToggleSetting<Settings>("Vibrate", "When a key is pressed", words: "haptic feedback", at: \.haptics),
    AmountSetting<Settings>("Key height", 34...64, step: 2, words: "size", at: \.keyHeight),
    AmountSetting<Settings>("Repeat every", 20...200, step: 10, words: "hold delay speed", show: { "\(Int($0.rounded())) ms" }, whole: \.keyRepeatMs),
]

private let barWithKeyboard: [Setting<Settings>] = [
    ToggleSetting<Settings>("Hide the key bar", words: "hardware bluetooth", at: \.hideBarWithKeyboard),
]

private let keyBarPage: [SettingsSection<Settings>] = [
    SettingsSection(nil, barKeys),
    SettingsSection("Feel", barFeel),
    SettingsSection("With a real keyboard", barWithKeyboard),
]

// ---- tabs and panes ----

private let resumeChoices: [Option<ResumeWithin>] = [
    Option(.never, "Never", "Always start at Home"),
    Option(.hour, "Within an hour"),
    Option(.halfDay, "Within 12 hours"),
    Option(.day, "Within a day"),
    Option(.always, "Always"),
]

private let whenOpens: [Setting<Settings>] = [
    PickSetting<Settings, ResumeWithin>("Go back to where I was", resumeChoices, words: "resume start launch workspace home", at: \.resume),
]

private let sizeChoices: [Option<SizeOnOpen>] = [
    Option(.watch, "Leave its size", "Until I type or fit it to the phone"),
    Option(.take, "Fit to this phone", "The other window changes too"),
]

private let smallestWidths: [Option<UInt32>] = [Option(0, "Off"), Option(80, "80"), Option(100, "100"), Option(120, "120")]

private let terminalSize: [Setting<Settings>] = [
    PickSetting<Settings, SizeOnOpen>("When a computer shows it too", sizeChoices, words: "resize watch take desktop columns", at: \.sizeOnOpen),
    PickSetting<Settings, UInt32>("Smallest width", smallestWidths, words: "minimum columns wide pan scroll sideways", inline: true, at: \.minColumns),
]

private let tabLooks: [Option<TabLook>] = [Option(.modern, "Roomy"), Option(.compact, "Compact"), Option(.sidebar, "Sidebar", "On wide screens")]

private let tabBar: [Setting<Settings>] = [
    PickSetting<Settings, TabLook>("Style", tabLooks, words: "tabs look sidebar vertical", at: \.tabLook),
    ToggleSetting<Settings>("Hide it with a single tab", words: "tabs", at: \.hideSingleTab),
    ToggleSetting<Settings>("Program icons", words: "tabs logo", at: \.tabIcons),
]

private let tabMarks: [Option<TabMark>] = [Option(.finished, "When a command finishes"), Option(.output, "On any output"), Option(.off, "Never")]

private let marks: [Setting<Settings>] = [
    PickSetting<Settings, TabMark>("News in other tabs", tabMarks, words: "activity dot mark", at: \.markActivity),
    ToggleSetting<Settings>("Bell", words: "tab mark alert", at: \.markBell),
]

private let panes: [Setting<Settings>] = [
    AmountSetting<Settings>("Dim the others", 0...60, step: 5, words: "inactive fade focus", show: { percent($0) }, whole: \.dimInactive),
    AmountSetting<Settings>("Floating pane width", 20...100, step: 5, words: "size", show: { percent($0) }, whole: \.floatingWidth),
    AmountSetting<Settings>("Floating pane height", 20...100, step: 5, words: "size", show: { percent($0) }, whole: \.floatingHeight),
]

private let closeChoices: [Option<CloseBusy>] = [Option(.ask, "Ask"), Option(.detach, "Keep it running", "Find it again at Home"), Option(.close, "End it")]

private let closing: [Setting<Settings>] = [
    PickSetting<Settings, CloseBusy>("While a program is running", closeChoices, words: "close tab busy detach confirm", at: \.closeBusy),
]

private let tabsPage: [SettingsSection<Settings>] = [
    SettingsSection("When goatty opens", whenOpens),
    SettingsSection("Terminal size", terminalSize),
    SettingsSection("Tab bar", tabBar),
    SettingsSection("Marks on tabs", marks),
    SettingsSection("Panes", panes),
    SettingsSection("Closing", closing),
]

// ---- notifications ----

private let tellWhen: [Setting<Settings>] = [
    ToggleSetting<Settings>("An agent needs me", words: "claude codex question permission waiting", at: \.notifyWaiting),
    ToggleSetting<Settings>("An agent is done", words: "claude codex finished", at: \.notifyDone),
    ToggleSetting<Settings>("A program sends a notification", words: "osc 9 777 bell", at: \.notifyPrograms),
]

private let inAppRules: [Option<NotifyRule>] = [Option(.always, "Always"), Option(.background, "When its tab isn't on screen"), Option(.never, "Never")]

private let tellWhere: [Setting<Settings>] = [
    // Outside of the app all of goatty's rules but one come to the same.
    ToggleSetting<Settings>(
        "While I use other apps", "As notifications of this phone", words: "system push background closed",
        get: { $0.notifySystem != .never }, set: { s, on in s.notifySystem = on ? .always : .never }
    ),
    PickSetting<Settings, NotifyRule>(
        "While I use goatty", inAppRules, words: "in-app toast banner",
        get: { $0.notifyInApp == .unfocused ? .never : $0.notifyInApp }, set: { s, v in s.notifyInApp = v }
    ),
]

private let lockScreen: [Setting<Settings>] = [
    ToggleSetting<Settings>("Show what they say", "Otherwise only that there's something", words: "private hidden text", at: \.lockScreenText),
]

private let notificationsPage: [SettingsSection<Settings>] = [
    SettingsSection("Tell me when", tellWhen),
    SettingsSection("Where", tellWhere),
    SettingsSection("Lock screen", lockScreen),
]

// ---- data ----

private let dataSavers: [Option<DataSaver>] = [Option(.auto, "On cellular", "And other metered networks"), Option(.on, "Always"), Option(.off, "Never")]

private let dataSettings: [Setting<Settings>] = [
    PickSetting<Settings, DataSaver>("Save data", dataSavers, words: "cellular mobile metered saver traffic", at: \.dataSaver),
]

private let hostSettings: [Setting<Settings>] = [
    ToggleSetting<Settings>("Show each computer once", "Uses whichever of its connections works", words: "merge duplicate connection fallback tailscale ssh", at: \.mergeWays),
]

private let hostListPage: [SettingsSection<Settings>] = [SettingsSection("Hosts", hostSettings)]

private let dataPage: [SettingsSection<Settings>] = [SettingsSection("Data", dataSettings)]

// ---- security ----

private let appLocks: [Option<AppLock>] = [
    Option(.off, "Never"),
    Option(.onOpen, "Whenever I leave it"),
    Option(.afterMinute, "After 1 minute"),
    Option(.afterFive, "After 5 minutes"),
    Option(.afterFifteen, "After 15 minutes"),
]

private let locking: [Setting<Settings>] = [
    PickSetting<Settings, AppLock>("Lock goatty", appLocks, words: "app lock face id touch id biometric passcode pin", at: \.appLock),
]

private let screenPrivacy: [Setting<Settings>] = [
    ToggleSetting<Settings>("Hide it in the app switcher", words: "recent apps preview", at: \.hideInSwitcher),
]

private let securityPage: [SettingsSection<Settings>] = [
    SettingsSection(nil, locking),
    SettingsSection("Screen", screenPrivacy),
]

// ---- touch and mouse ----

private let linkTaps: [Option<LinkTap>] = [Option(.ask, "Show where it goes"), Option(.open, "Open web pages at once"), Option(.off, "Nothing")]

private let menuClicks: [Option<MenuClick>] = [
    Option(.menu, "Terminal menu", "Programs that use the mouse get the click"),
    Option(.always, "Terminal menu, always"),
    Option(.paste, "Copy or paste"),
    Option(.off, "Nothing"),
]

private let taps: [Setting<Settings>] = [
    PickSetting<Settings, LinkTap>("Tap on a link", linkTaps, words: "url open", at: \.linkTap),
    PickSetting<Settings, MenuClick>("Two-finger tap", menuClicks, words: "right click context menu", at: \.menuClick),
]

private let gestures: [Setting<Settings>] = [
    ToggleSetting<Settings>("Pinch to change the text size", words: "zoom", at: \.pinchZoom),
    ToggleSetting<Settings>("Swipe between tabs", words: "sessions gesture", at: \.swipeSessions),
    ToggleSetting<Settings>("Swipe between panes", "Then on to the next tab", words: "splits gesture", at: \.swipePanes),
]

private let phoneSettings: [Setting<Settings>] = [
    ToggleSetting<Settings>("Keep the screen on", "While a terminal is open", words: "sleep timeout awake", at: \.keepScreenOn),
]

private let linkMice: [Option<LinkMouse>] = [Option(.ctrlClick, "Ctrl+click"), Option(.click, "Click"), Option(.off, "Nothing")]

private let mouse: [Setting<Settings>] = [
    AmountSetting<Settings>("Lines per wheel step", 1...20, step: 1, words: "scroll speed", whole: \.scrollLines),
    AmountSetting<Settings>("Trackpad speed", 25...400, step: 25, words: "touchpad scroll", show: { percent($0) }, whole: \.touchpadSpeed),
    PickSetting<Settings, LinkMouse>("Open links with", linkMice, words: "url", inline: true, at: \.linkMouse),
    ToggleSetting<Settings>("Middle click pastes", words: "primary selection", at: \.middleClickPastes),
]

private let touchPage: [SettingsSection<Settings>] = [
    SettingsSection("Taps", taps),
    SettingsSection("Gestures", gestures),
    SettingsSection("Phone", phoneSettings),
    SettingsSection("Mouse and trackpad", mouse),
]

// ---- copy and paste ----

private let programClipboards: [Option<ProgramClipboard>] = [Option(.notify, "Yes, and tell me"), Option(.quiet, "Yes"), Option(.deny, "No")]

private let copying: [Setting<Settings>] = [
    ToggleSetting<Settings>("Copy when selecting", words: "auto selection", at: \.autoCopy),
    ToggleSetting<Settings>("Unselect after copying", words: "clear selection", at: \.clearAfterCopy),
    PickSetting<Settings, ProgramClipboard>("Programs may copy", programClipboards, words: "osc 52 clipboard access", at: \.programClipboard),
]

private let pasteQuestions: [Option<ConfirmPaste>] = [
    Option(.suspicious, "When it looks risky", "Commands and hidden characters"),
    Option(.multiline, "Also for several lines"),
    Option(.never, "Never"),
]

private let pasting: [Setting<Settings>] = [
    PickSetting<Settings, ConfirmPaste>("Ask before pasting", pasteQuestions, words: "confirm warning safety multiline", at: \.confirmPaste),
]

private let clipboardPage: [SettingsSection<Settings>] = [
    SettingsSection("Copy", copying),
    SettingsSection("Paste", pasting),
]

// ---- troubleshooting ----

private let shellTrouble: [Setting<Settings>] = [
    LinkSetting<Settings>("Shell check", .stethoscope, .health, words: "doctor status startup time slow problems", now: { _ in "What is set up, and how fast it starts" }),
    LinkSetting<Settings>("Earlier versions", .history, .versions, words: "rollback undo generations restore", now: { _ in "Go back to how the shell was" }),
]

private let terminalTrouble: [Setting<Settings>] = [
    ToggleSetting<Settings>("Show drawing times", "Over the terminal", words: "stats fps debug performance latency", at: \.showStats),
]

private let troubleshootingPage: [SettingsSection<Settings>] = [
    SettingsSection("Shell", shellTrouble),
    SettingsSection("Terminal", terminalTrouble),
]

// ---- pages and places ----

enum SettingsPage: String, CaseIterable, Hashable {
    case appearance, keyboard, keyBar, touch, clipboard, tabs, notifications, hostList, data, security, troubleshooting

    var title: String {
        switch self {
        case .appearance: "Appearance"
        case .keyboard: "Keyboard"
        case .keyBar: "Key bar"
        case .touch: "Touch and mouse"
        case .clipboard: "Copy and paste"
        case .tabs: "Tabs and panes"
        case .notifications: "Notifications"
        case .hostList: "Host list"
        case .data: "Data"
        case .security: "Security and privacy"
        case .troubleshooting: "Troubleshooting"
        }
    }

    var icon: Icon {
        switch self {
        case .appearance: .palette
        case .keyboard: .keyboard
        case .keyBar: .command
        case .touch: .hand
        case .clipboard: .clipboardPaste
        case .tabs: .columns2
        case .notifications: .bell
        case .hostList: .server
        case .data: .activity
        case .security: .shield
        case .troubleshooting: .stethoscope
        }
    }

    var summary: String {
        switch self {
        case .appearance: "Theme, font, text size, cursor"
        case .keyboard: "Typing, shortcuts, composer"
        case .keyBar: "Keys, height, vibration"
        case .touch: "Taps, gestures, scrolling"
        case .clipboard: "Selecting, safe pasting"
        case .tabs: "Tab bar, terminal size, start"
        case .notifications: "Agents and programs"
        case .hostList: "Computers with several connections"
        case .data: "Cellular and metered networks"
        case .security: "App lock, app switcher"
        case .troubleshooting: "Shell check, problems"
        }
    }

    var sections: [SettingsSection<Settings>] {
        switch self {
        case .appearance: appearancePage
        case .keyboard: keyboardPage
        case .keyBar: keyBarPage
        case .touch: touchPage
        case .clipboard: clipboardPage
        case .tabs: tabsPage
        case .notifications: notificationsPage
        case .hostList: hostListPage
        case .data: dataPage
        case .security: securityPage
        case .troubleshooting: troubleshootingPage
        }
    }
}

/// A place among the settings that isn't a list of the app's own.
struct SettingPlace {
    let title: String
    let icon: Icon
    let summary: String
    let to: Screen
    /// For the search.
    let words: String

    init(_ title: String, _ icon: Icon, _ summary: String, _ to: Screen, words: String = "") {
        self.title = title
        self.icon = icon
        self.summary = summary
        self.to = to
        self.words = words
    }
}

extension SettingsPage {
    var place: SettingPlace { SettingPlace(title, icon, summary, .settingsOf(self)) }
}

extension ShellPage {
    var place: SettingPlace { SettingPlace(title, icon, summary, .shellOf(self)) }
}

/// What the settings start with: goatty's groups on a computer, with what a phone has besides.
struct Shelf {
    let title: String
    let places: [SettingPlace]

    init(_ title: String, _ places: [SettingPlace]) {
        self.title = title
        self.places = places
    }
}

private let lookPlaces: [SettingPlace] = [
    SettingsPage.appearance.place,
    SettingPlace("Prompt", .terminal, "What stands before commands", .prompt, words: "starship ps1 look powerline segments"),
]

private let behaviorPages: [SettingsPage] = [.keyboard, .keyBar, .touch, .clipboard, .tabs, .notifications]

private let shellPlaces: [SettingPlace] = ShellPage.allCases.map { $0.place } + [
    SettingPlace("Plugins", .puzzle, "Suggestions, colors, tools", .plugins, words: "extensions addons install registry"),
]

private let commandPlaces: [SettingPlace] = [
    SettingPlace("Snippets", .braces, "Commands with blanks to fill in", .snippets, words: "templates insert"),
    SettingPlace("Aliases", .tag, "Short names for commands", .aliases, words: "shortcut suffix open files with"),
    SettingPlace("Expansions", .replace, "Words that turn into commands", .expansions, words: "abbreviations expand as you type"),
    SettingPlace("Custom commands", .play, "For the search and the key bar", .commands, words: "run program palette"),
]

private let connectionPlaces: [SettingPlace] = [
    SettingPlace("Sync", .arrowLeftRight, "One shell setup for all hosts", .sync, words: "shared config same settings share trust devices conflicts other computers machines everywhere"),
    SettingPlace("SSH keys", .keyRound, "Sign in without passwords", .keys, words: "login identity"),
    SettingsPage.hostList.place,
    SettingsPage.data.place,
]

private let appPlaces: [SettingPlace] = [
    SettingsPage.security.place,
    SettingsPage.troubleshooting.place,
    SettingPlace("Backup", .archive, "Save, restore, copy from a computer", .backup, words: "export import profile reset"),
    SettingPlace("About", .info, "Version \(appVersion)", .about, words: "version licences source"),
]

let SHELVES: [Shelf] = [
    Shelf("Look", lookPlaces),
    Shelf("Behavior", behaviorPages.map { $0.place }),
    Shelf("Shell", shellPlaces),
    Shelf("Commands", commandPlaces),
    Shelf("Connections", connectionPlaces),
    Shelf("goatty", appPlaces),
]
