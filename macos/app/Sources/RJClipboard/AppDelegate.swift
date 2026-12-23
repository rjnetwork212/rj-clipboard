import AppKit
import RJKit

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate, NSMenuDelegate {
    private var controller: AppController?
    private var statusItem: NSStatusItem?

    func applicationDidFinishLaunching(_ notification: Notification) {
        if let id = Bundle.main.bundleIdentifier,
            NSRunningApplication.runningApplications(withBundleIdentifier: id).count > 1
        {
            NSApp.terminate(nil)
            return
        }
        NSApp.mainMenu = editMenu()
        do {
            let controller = try AppController()
            self.controller = controller
            addStatusItem()
            controller.onStatusChange = { [weak self] in self?.updateIcon() }
            controller.start()
            updateIcon()
        } catch {
            let alert = NSAlert()
            alert.messageText = "RJ Clipboard tidak bisa dijalankan"
            alert.informativeText = error.localizedDescription
            alert.runModal()
            NSApp.terminate(nil)
        }
    }

    /// Opening the app again (Finder, Spotlight) shows the history.
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows: Bool) -> Bool {
        controller?.showPanel()
        return false
    }

    /// Without a main menu ⌘C, ⌘V and ⌘A do nothing in text fields.
    private func editMenu() -> NSMenu {
        let edit = NSMenu(title: "Edit")
        edit.addItem(withTitle: "Urungkan", action: Selector(("undo:")), keyEquivalent: "z")
        edit.addItem(withTitle: "Ulangi", action: Selector(("redo:")), keyEquivalent: "Z")
        edit.addItem(.separator())
        edit.addItem(withTitle: "Potong", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
        edit.addItem(withTitle: "Salin", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
        edit.addItem(withTitle: "Tempel", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
        edit.addItem(withTitle: "Pilih Semua", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
        let item = NSMenuItem()
        item.submenu = edit
        let main = NSMenu()
        main.addItem(item)
        return main
    }

    private func addStatusItem() {
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        let menu = NSMenu()
        menu.delegate = self
        item.menu = menu
        statusItem = item
    }

    private func updateIcon() {
        let paused = controller?.paused == true
        let image = NSImage(
            systemSymbolName: paused ? "pause.circle" : "doc.on.clipboard",
            accessibilityDescription: paused ? "RJ Clipboard, dijeda" : "RJ Clipboard")
        statusItem?.button?.image = image
    }

    func menuNeedsUpdate(_ menu: NSMenu) {
        guard let controller else { return }
        menu.removeAllItems()
        func add(_ title: String, _ action: Selector, _ key: String = "") {
            menu.addItem(withTitle: title, action: action, keyEquivalent: key).target = self
        }
        let symbols = controller.shortcutSymbols.map { "  (\($0))" } ?? ""
        add("Buka Riwayat" + symbols, #selector(openHistory))
        add(controller.paused ? "Lanjutkan Perekaman" : "Jeda Perekaman", #selector(togglePause))
        menu.addItem(.separator())
        add("Pengaturan…", #selector(openSettings), ",")
        add("Keluar", #selector(quit), "q")
    }

    @objc private func openHistory() { controller?.showPanel() }
    @objc private func togglePause() { controller?.togglePause() }
    @objc private func openSettings() { controller?.showSettings() }
    @objc private func quit() { NSApp.terminate(nil) }
}
