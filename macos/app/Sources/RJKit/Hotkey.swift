import AppKit
import Carbon

/// A global shortcut in the notation of the settings file, e.g. "<Super><Shift>v".
public struct Shortcut: Equatable {
    public let keyCode: UInt16
    private let flags: NSEvent.ModifierFlags
    private let key: String

    /// ANSI virtual key codes by GNOME key name.
    private static let keys: [String: UInt16] = [
        "a": 0, "s": 1, "d": 2, "f": 3, "h": 4, "g": 5, "z": 6, "x": 7, "c": 8, "v": 9, "b": 11,
        "q": 12, "w": 13, "e": 14, "r": 15, "y": 16, "t": 17, "1": 18, "2": 19, "3": 20, "4": 21,
        "6": 22, "5": 23, "equal": 24, "9": 25, "7": 26, "minus": 27, "8": 28, "0": 29, "o": 31,
        "u": 32, "i": 34, "p": 35, "l": 37, "j": 38, "k": 40, "semicolon": 41, "comma": 43,
        "slash": 44, "n": 45, "m": 46, "period": 47, "space": 49, "grave": 50,
        "F1": 122, "F2": 120, "F3": 99, "F4": 118, "F5": 96, "F6": 97, "F7": 98, "F8": 100,
        "F9": 101, "F10": 109, "F11": 103, "F12": 111,
    ]
    private static let labels = [
        "equal": "=", "minus": "-", "semicolon": ";", "comma": ",", "slash": "/", "period": ".",
        "space": "Spasi", "grave": "`",
    ]
    private static let modifiers: [(name: String, flag: NSEvent.ModifierFlags, symbol: String, carbon: Int)] = [
        ("Control", .control, "⌃", controlKey), ("Alt", .option, "⌥", optionKey),
        ("Shift", .shift, "⇧", shiftKey), ("Super", .command, "⌘", cmdKey),
    ]

    public init?(accelerator: String) {
        var rest = Substring(accelerator)
        var flags: NSEvent.ModifierFlags = []
        while rest.hasPrefix("<") {
            guard let close = rest.firstIndex(of: ">") else { return nil }
            var name = String(rest[rest.index(after: rest.startIndex)..<close])
            if name == "Primary" { name = "Control" }
            guard let modifier = Self.modifiers.first(where: { $0.name == name }) else { return nil }
            flags.insert(modifier.flag)
            rest = rest[rest.index(after: close)...]
        }
        guard let code = Self.keys[String(rest)] else { return nil }
        self.init(key: String(rest), keyCode: code, flags: flags)
    }

    public init?(keyCode: UInt16, flags: NSEvent.ModifierFlags) {
        guard let key = Self.keys.first(where: { $0.value == keyCode })?.key else { return nil }
        self.init(key: key, keyCode: keyCode, flags: flags.intersection([.control, .option, .shift, .command]))
    }

    private init?(key: String, keyCode: UInt16, flags: NSEvent.ModifierFlags) {
        // a plain letter would take that key away from every application
        let function = key.count > 1 && key.hasPrefix("F")
        guard function || !flags.isDisjoint(with: [.control, .option, .command]) else { return nil }
        self.key = key
        self.keyCode = keyCode
        self.flags = flags
    }

    public var accelerator: String {
        Self.modifiers.filter { flags.contains($0.flag) }.map { "<\($0.name)>" }.joined() + key
    }

    public var symbols: String {
        Self.modifiers.filter { flags.contains($0.flag) }.map(\.symbol).joined()
            + (Self.labels[key] ?? key.uppercased())
    }

    var carbonModifiers: UInt32 {
        UInt32(Self.modifiers.filter { flags.contains($0.flag) }.reduce(0) { $0 | $1.carbon })
    }
}

/// The system-wide shortcut. Carbon needs no permission.
public final class Hotkey {
    private var reference: EventHotKeyRef?
    private var handler: EventHandlerRef?
    private var action: () -> Void = {}

    public init() {}

    public func unregister() {
        if let reference { UnregisterEventHotKey(reference) }
        reference = nil
    }

    /// False when macOS refuses, usually because another app owns the keys.
    public func register(_ shortcut: Shortcut, action: @escaping () -> Void) -> Bool {
        unregister()
        self.action = action
        if handler == nil {
            var spec = EventTypeSpec(
                eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
            InstallEventHandler(
                GetApplicationEventTarget(),
                { _, _, context in
                    guard let context else { return noErr }
                    Unmanaged<Hotkey>.fromOpaque(context).takeUnretainedValue().action()
                    return noErr
                },
                1, &spec, Unmanaged.passUnretained(self).toOpaque(), &handler)
        }
        let id = EventHotKeyID(signature: OSType(0x524A_4342), id: 1)  // "RJCB"
        let status = RegisterEventHotKey(
            UInt32(shortcut.keyCode), shortcut.carbonModifiers, id, GetApplicationEventTarget(), 0,
            &reference)
        return status == noErr
    }
}
