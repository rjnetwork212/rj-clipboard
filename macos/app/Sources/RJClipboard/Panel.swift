import AppKit
import RJKit

/// A floating panel that takes the keyboard without activating the app, so the
/// previous app stays in front and receives the paste.
private final class FloatingPanel: NSPanel {
    override var canBecomeKey: Bool { true }
}

@MainActor
final class PanelController: NSObject, NSWindowDelegate {
    private unowned let controller: AppController
    private var panel: FloatingPanel?
    private var keys: Any?

    init(controller: AppController) {
        self.controller = controller
    }

    var isVisible: Bool { panel?.isVisible == true }

    private func make() -> FloatingPanel {
        let panel = FloatingPanel(
            contentRect: NSRect(x: 0, y: 0, width: 440, height: 560),
            styleMask: [.titled, .fullSizeContentView, .resizable, .nonactivatingPanel],
            backing: .buffered, defer: false)
        panel.titleVisibility = .hidden
        panel.titlebarAppearsTransparent = true
        for button in [NSWindow.ButtonType.closeButton, .miniaturizeButton, .zoomButton] {
            panel.standardWindowButton(button)?.isHidden = true
        }
        panel.level = .floating
        panel.collectionBehavior = [.moveToActiveSpace, .fullScreenAuxiliary]
        panel.hidesOnDeactivate = false
        panel.isReleasedWhenClosed = false
        panel.isMovableByWindowBackground = true
        panel.contentView = panelContentView(PanelView(controller: controller))
        panel.minSize = NSSize(width: 360, height: 360)
        panel.delegate = self
        return panel
    }

    func show(atPointer: Bool) {
        let panel = self.panel ?? make()
        self.panel = panel
        let pointer = NSEvent.mouseLocation
        let screen = NSScreen.screens.first { $0.frame.contains(pointer) } ?? NSScreen.main
        if let area = screen?.visibleFrame {
            let size = panel.frame.size
            let center = CGPoint(x: area.midX - size.width / 2, y: area.midY + size.height / 2)
            panel.setFrameOrigin(panelOrigin(pointer: atPointer ? pointer : center, size: size, screen: area))
        }
        panel.makeKeyAndOrderFront(nil)
        if keys == nil {
            keys = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
                let handled = MainActor.assumeIsolated { self?.handle(event) == true }
                return handled ? nil : event
            }
        }
    }

    private func handle(_ event: NSEvent) -> Bool {
        // sheets keep their own keys, as does an input method mid-composition
        guard let panel, event.window === panel, panel.attachedSheet == nil, controller.sheet == nil,
            (panel.firstResponder as? NSTextView)?.hasMarkedText() != true,
            let command = PanelCommand(
                keyCode: event.keyCode, flags: event.modifierFlags,
                queryEmpty: controller.model.query.isEmpty, isRepeat: event.isARepeat)
        else { return false }
        controller.perform(command)
        return true
    }

    func close() {
        controller.sheet = nil
        panel?.orderOut(nil)
    }

    func windowDidResignKey(_ notification: Notification) {
        // a sheet or a context menu takes key status without leaving the panel
        DispatchQueue.main.async { [weak self] in
            guard let self, let panel = self.panel, !panel.isKeyWindow, panel.attachedSheet == nil,
                self.controller.sheet == nil
            else { return }
            self.close()
        }
    }
}
