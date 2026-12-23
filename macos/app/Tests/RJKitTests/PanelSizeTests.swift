import AppKit
import SwiftUI
import Testing
@testable import RJKit

/// A wrapping banner must not resize the panel: it did, to the screen's height.
@MainActor @Test func wrappingTextDoesNotResizeThePanel() {
    let size = NSSize(width: 440, height: 560)
    let window = NSWindow(
        contentRect: NSRect(origin: .zero, size: size), styleMask: [.titled, .resizable],
        backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    let banner = String(repeating: "Sudah disalin, tekan perintah V. ", count: 4)
    window.contentView = panelContentView(
        VStack {
            HStack {
                Text(banner).fixedSize(horizontal: false, vertical: true)
                Button("Buka Pengaturan") {}
            }
            Spacer()
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity))
    window.setFrameOrigin(NSPoint(x: -4000, y: -4000))
    window.orderFrontRegardless()
    RunLoop.current.run(until: Date().addingTimeInterval(0.5))
    #expect(window.contentView?.frame.height == size.height)
    window.orderOut(nil)
}
