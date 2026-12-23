import AppKit
import SwiftUI

/// SwiftUI content for a window whose size belongs to the user: by default the
/// content's minimum size is forced onto the window, and a wrapping text
/// measures as tall as the screen.
@MainActor public func panelContentView(_ view: some View) -> NSView {
    let host = NSHostingView(rootView: view)
    host.sizingOptions = []
    return host
}
