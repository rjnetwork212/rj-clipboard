import AppKit
import Testing
@testable import RJKit

@Test func parsesDefault() throws {
    let shortcut = try #require(Shortcut(accelerator: "<Super><Shift>v"))
    #expect(shortcut.symbols == "⇧⌘V")
    #expect(shortcut.keyCode == 9)
    #expect(Shortcut(keyCode: 9, flags: [.command, .shift])?.accelerator == "<Shift><Super>v")
    #expect(Shortcut(accelerator: "<Control>grave")?.symbols == "⌃`")
    #expect(Shortcut(accelerator: "F8")?.symbols == "F8")
}

@Test(arguments: ["", "v", "<Shift>v", "<Super>", "<Hyper>v", "<Super>nope", "<Super"])
func rejectsPlainLetter(bad: String) {
    #expect(Shortcut(accelerator: bad) == nil)
}

@Test func keysBecomeCommands() {
    func command(_ code: UInt16, _ flags: NSEvent.ModifierFlags = [], empty: Bool = true, repeated: Bool = false)
        -> PanelCommand?
    {
        PanelCommand(keyCode: code, flags: flags, queryEmpty: empty, isRepeat: repeated)
    }
    #expect(command(125) == .down)
    #expect(command(126) == .up)
    #expect(command(36) == .paste(plain: false))
    #expect(command(36, .shift) == .paste(plain: true))
    #expect(command(53) == .escape)
    #expect(command(18, .command) == .quick(0))
    #expect(command(29, .command) == .quick(9))
    #expect(command(16, .command) == .preview)
    #expect(command(51, .command) == .delete)
    #expect(command(51) == .goUp)
    #expect(command(51, empty: false) == nil, "backspace edits the search")
    #expect(command(117) == .delete)
    #expect(command(117, repeated: true) == nil, "a held key must not wipe the history")
    #expect(command(0) == nil, "letters go to the search field")
}

@Test func pasteNeedsAccessibility() {
    #expect(PasteOutcome(autoPaste: true, trusted: true) == .paste)
    #expect(PasteOutcome(autoPaste: true, trusted: false) == .copiedNeedsAccess)
    #expect(PasteOutcome(autoPaste: false, trusted: false) == .copied)
}

@Test func panelStaysOnScreen() {
    let screen = CGRect(x: 100, y: 0, width: 1000, height: 800)
    let size = CGSize(width: 400, height: 500)
    // the panel hangs from the pointer: macOS y grows upward
    #expect(panelOrigin(pointer: CGPoint(x: 200, y: 700), size: size, screen: screen) == CGPoint(x: 200, y: 200))
    #expect(panelOrigin(pointer: CGPoint(x: 1090, y: 20), size: size, screen: screen) == CGPoint(x: 700, y: 0))
    #expect(panelOrigin(pointer: CGPoint(x: 0, y: 900), size: size, screen: screen) == CGPoint(x: 100, y: 300))
}
