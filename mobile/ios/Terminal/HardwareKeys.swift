import UIKit

/// Turns the keys of a real keyboard into the core's.
@MainActor
enum HardwareKeys {
    /// The right Option key picks characters, as AltGr does elsewhere.
    private static var rightOption = false

    /// Keeps track of the keys that change others.
    static func note(_ key: UIKey, down: Bool) { if key.keyCode == .keyboardRightAlt { rightOption = down } }

    /// Nil: not a key for the terminal, or a dead key waiting for its letter.
    static func input(_ key: UIKey, _ phase: KeyPhase) -> KeyInput? {
        let flags = key.modifierFlags
        let picks = flags.contains(.alternate) && picksCharacter(key)
        let mods = KeyMods(ctrl: flags.contains(.control), alt: flags.contains(.alternate) && !picks, shift: flags.contains(.shift), logo: flags.contains(.command))
        if let code = named(key.keyCode) { return KeyInput(code: code, mods: mods, phase: phase, base: nil) }
        let plain = key.charactersIgnoringModifiers
        guard !isModifier(key), !plain.isEmpty, !plain.hasPrefix("UIKeyInput") else { return nil }
        var text = key.characters
        // With one of these down the phone gives control characters, or others of its own.
        if mods.ctrl || mods.alt || mods.logo { text = mods.shift && plain.count == 1 ? plain.uppercased() : plain }
        guard let first = text.unicodeScalars.first, first.value >= 0x20, first.value != 0x7f else { return nil }
        return KeyInput(code: .text(text: text), mods: mods, phase: phase, base: plain.lowercased())
    }

    /// Option is Alt, but not where a character that every shell needs is behind it: an @ on a German keyboard.
    private static func picksCharacter(_ key: UIKey) -> Bool {
        if rightOption { return !key.characters.isEmpty }
        guard let c = key.characters.unicodeScalars.first, key.characters.unicodeScalars.count == 1 else { return false }
        return c.value > 0x20 && c.value < 0x7f && key.characters.lowercased() != key.charactersIgnoringModifiers.lowercased() && !key.modifierFlags.contains(.control)
    }

    private static func named(_ code: UIKeyboardHIDUsage) -> KeyCode? {
        switch code {
        case .keyboardReturnOrEnter, .keypadEnter, .keyboardReturn: .enter
        case .keyboardDeleteOrBackspace: .backspace
        case .keyboardDeleteForward: .delete
        case .keyboardTab: .tab
        case .keyboardEscape: .escape
        case .keyboardSpacebar: .space
        case .keyboardUpArrow: .up
        case .keyboardDownArrow: .down
        case .keyboardLeftArrow: .left
        case .keyboardRightArrow: .right
        case .keyboardHome: .home
        case .keyboardEnd: .end
        case .keyboardPageUp: .pageUp
        case .keyboardPageDown: .pageDown
        case .keyboardInsert: .insert
        default:
            // F1 to F12 follow each other.
            if (UIKeyboardHIDUsage.keyboardF1.rawValue...UIKeyboardHIDUsage.keyboardF12.rawValue).contains(code.rawValue) {
                .f(number: UInt8(code.rawValue - UIKeyboardHIDUsage.keyboardF1.rawValue + 1))
            } else { nil }
        }
    }

    static func isModifier(_ key: UIKey) -> Bool {
        switch key.keyCode {
        case .keyboardLeftAlt, .keyboardRightAlt, .keyboardLeftControl, .keyboardRightControl, .keyboardLeftShift, .keyboardRightShift,
             .keyboardLeftGUI, .keyboardRightGUI, .keyboardCapsLock, .keypadNumLock, .keyboardLockingCapsLock: true
        default: false
        }
    }
}

extension KeyMods {
    static let none = KeyMods(ctrl: false, alt: false, shift: false, logo: false)
    init(_ flags: UIKeyModifierFlags) {
        self.init(ctrl: flags.contains(.control), alt: flags.contains(.alternate), shift: flags.contains(.shift), logo: flags.contains(.command))
    }
}
