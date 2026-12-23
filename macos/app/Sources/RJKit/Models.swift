import Foundation

/// Format name (as on Linux) to bytes.
public typealias Formats = [String: Data]

public struct Clip: Decodable, Equatable, Identifiable {
    public enum Kind: String, Decodable { case text, link, image, file, data }
    public let id: Int64
    public let title: String
    /// First characters only; `Core.text` gives all of it.
    public let text: String
    public let pinned: Bool
    public let group: Int64?
    public let used: Double
    public let app: String
    public let kind: Kind
}

public struct ClipGroup: Decodable, Equatable, Identifiable {
    public let id: Int64
    public let name: String
    public let parent: Int64?

    public init(id: Int64, name: String, parent: Int64?) {
        self.id = id
        self.name = name
        self.parent = parent
    }
}

public struct Listing: Decodable, Equatable {
    public let groups: [ClipGroup]
    public let path: [String]
    public let clips: [Clip]
}

public struct Status: Decodable, Equatable {
    public let paused: Bool
    public let configError: String?
    public let syncError: String?
    public let version: Int64

    enum CodingKeys: String, CodingKey {
        case paused, version
        case configError = "config_error"
        case syncError = "sync_error"
    }
}

/// Mirrors `Config` in src/config.rs; every field must be here or saving resets it.
public struct Settings: Codable, Equatable {
    public var maxClips: Int
    public var expireDays: Int
    public var alwaysOnTop: Bool
    public var followMouse: Bool
    public var hotkey: String
    public var singleClickPaste: Bool
    public var pasteKeys: String
    public var appPasteKeys: [String: String]
    public var excludeApps: [String]
    public var releaseSession: Bool
    public var syncPassword: String
    public var syncListen: Bool
    public var syncPort: Int
    public var syncPeers: [String]
    public var syncSetClipboard: Bool

    enum CodingKeys: String, CodingKey {
        case hotkey
        case maxClips = "max_clips"
        case expireDays = "expire_days"
        case alwaysOnTop = "always_on_top"
        case followMouse = "follow_mouse"
        case singleClickPaste = "single_click_paste"
        case pasteKeys = "paste_keys"
        case appPasteKeys = "app_paste_keys"
        case excludeApps = "exclude_apps"
        case releaseSession = "release_session"
        case syncPassword = "sync_password"
        case syncListen = "sync_listen"
        case syncPort = "sync_port"
        case syncPeers = "sync_peers"
        case syncSetClipboard = "sync_set_clipboard"
    }
}
