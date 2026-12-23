import AppKit
import ApplicationServices

/// What choosing a clip does, depending on the setting and the permission.
public enum PasteOutcome: Equatable {
    case paste, copied, copiedNeedsAccess

    public init(autoPaste: Bool, trusted: Bool) {
        self = !autoPaste ? .copied : trusted ? .paste : .copiedNeedsAccess
    }
}

/// Presses ⌘V, which needs the Accessibility permission.
public enum Paster {
    public static var trusted: Bool { AXIsProcessTrusted() }

    public static func paste() {
        let source = CGEventSource(stateID: .combinedSessionState)
        for down in [true, false] {
            let event = CGEvent(keyboardEventSource: source, virtualKey: 9, keyDown: down)  // V
            event?.flags = .maskCommand
            event?.post(tap: .cghidEventTap)
        }
    }

    /// Shows the system prompt and opens the settings page.
    public static func requestAccess() {
        let prompt = kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String
        _ = AXIsProcessTrustedWithOptions([prompt: true] as CFDictionary)
        let page = "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
        if let url = URL(string: page) { NSWorkspace.shared.open(url) }
    }
}

/// Keys the panel handles itself; everything else goes to the search field.
public enum PanelCommand: Equatable {
    case up, down, escape, goUp, delete, preview, edit, properties, pin, settings
    case paste(plain: Bool)
    case quick(Int)

    public init?(keyCode: UInt16, flags: NSEvent.ModifierFlags, queryEmpty: Bool, isRepeat: Bool) {
        let command = flags.contains(.command)
        let numbers: [UInt16] = [18, 19, 20, 21, 23, 22, 26, 28, 25, 29]  // 1…9, 0
        switch keyCode {
        case 126: self = .up
        case 125: self = .down
        case 53: self = .escape
        case 36, 76: self = .paste(plain: flags.contains(.shift))
        case 16 where command: self = .preview  // ⌘Y
        case 14 where command: self = .edit
        case 34 where command: self = .properties
        case 35 where command: self = .pin
        case 43 where command: self = .settings
        case 51 where command, 117 where command: self = .delete
        // with text in the search box these edit the text instead
        case 51 where queryEmpty && !isRepeat: self = .goUp
        case 117 where queryEmpty && !isRepeat: self = .delete
        default:
            guard command, let index = numbers.firstIndex(of: keyCode) else { return nil }
            self = .quick(index)
        }
    }
}

/// Bottom-left corner of a panel whose top-left sits at the pointer, kept on screen.
public func panelOrigin(pointer: CGPoint, size: CGSize, screen: CGRect) -> CGPoint {
    CGPoint(
        x: max(screen.minX, min(pointer.x, screen.maxX - size.width)),
        y: max(screen.minY, min(pointer.y - size.height, screen.maxY - size.height)))
}
