import AppKit
import RJKit
import SwiftUI

/// Icons, thumbnails and wording shared by the views.
@MainActor
enum Theme {
    private static var icons: [String: NSImage] = [:]
    private static var names: [String: String] = [:]
    private static var thumbnails: [Int64: NSImage] = [:]

    private static func appURL(_ id: String) -> URL? {
        id.isEmpty ? nil : NSWorkspace.shared.urlForApplication(withBundleIdentifier: id)
    }

    static func icon(app id: String) -> NSImage? {
        if let icon = icons[id] { return icon }
        guard let url = appURL(id) else { return nil }
        icons[id] = NSWorkspace.shared.icon(forFile: url.path)
        return icons[id]
    }

    static func name(app id: String) -> String {
        if let name = names[id] { return name }
        let name = appURL(id).map { FileManager.default.displayName(atPath: $0.path) } ?? id
        names[id] = name.hasSuffix(".app") ? String(name.dropLast(4)) : name
        return names[id] ?? id
    }

    static func image(of formats: Formats) -> NSImage? {
        ["image/png", "image/jpeg", "image/bmp"].lazy.compactMap { formats[$0] }.first
            .flatMap(NSImage.init(data:))
    }

    static func thumbnail(_ clip: Clip, core: Core) -> NSImage? {
        if let small = thumbnails[clip.id] { return small }
        guard let full = (try? core.formats(clip.id)).flatMap(image), full.size.width > 0 else { return nil }
        let scale = min(1, 96 / max(full.size.width, full.size.height))
        let size = NSSize(width: full.size.width * scale, height: full.size.height * scale)
        let small = NSImage(size: size, flipped: false) { rect in
            full.draw(in: rect)
            return true
        }
        if thumbnails.count >= 300 { thumbnails.removeAll() }
        thumbnails[clip.id] = small
        return small
    }

    static func symbol(_ kind: Clip.Kind) -> String {
        switch kind {
        case .text: "text.alignleft"
        case .link: "link"
        case .image: "photo"
        case .file: "doc"
        case .data: "shippingbox"
        }
    }

    /// One line for the list.
    static func headline(_ clip: Clip) -> String {
        if !clip.title.isEmpty { return clip.title }
        if clip.kind == .file {
            let files = clip.text.split(separator: "\n").map {
                URL(string: String($0))?.lastPathComponent ?? String($0)
            }
            if !files.isEmpty { return files.joined(separator: ", ") }
        }
        let line = clip.text.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        if !line.isEmpty { return line }
        return clip.kind == .image ? "Gambar" : "Data tanpa teks"
    }

    static func when(_ seconds: Double) -> String {
        let age = Date().timeIntervalSince1970 - seconds
        if age < 60 { return "baru saja" }
        let format = RelativeDateTimeFormatter()
        format.locale = Locale(identifier: "id_ID")
        return format.localizedString(for: Date(timeIntervalSince1970: seconds), relativeTo: Date())
    }
}
