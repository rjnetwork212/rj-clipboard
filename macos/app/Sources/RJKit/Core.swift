import CRJ
import Foundation

public struct CoreError: LocalizedError, Equatable {
    public let message: String
    public var errorDescription: String? { message }
}

/// The Rust core. The only file that touches C. Use from one thread.
public final class Core {
    private let handle: OpaquePointer

    public init(directory: URL) throws {
        guard let handle = rj_open(directory.path) else {
            throw CoreError(message: "Riwayat tidak bisa dibuka: \(directory.path)")
        }
        self.handle = handle
    }

    deinit { rj_close(handle) }

    private struct Reply<Value: Decodable>: Decodable {
        let ok: Bool
        let value: Value?
        let error: String?
    }

    private struct Ignored: Decodable {
        init(from decoder: Decoder) throws {}
    }

    private func reply<Value: Decodable>(
        _ command: String, _ fields: [String: Any], as type: Value.Type
    ) throws -> Reply<Value> {
        var request = fields
        request["cmd"] = command
        let data = try JSONSerialization.data(withJSONObject: request)
        guard let answer = rj_call(handle, String(decoding: data, as: UTF8.self)) else {
            throw CoreError(message: "inti tidak menjawab")
        }
        defer { rj_free(answer) }
        let reply = try JSONDecoder().decode(Reply<Value>.self, from: Data(String(cString: answer).utf8))
        guard reply.ok else { throw CoreError(message: reply.error ?? "galat tidak dikenal") }
        return reply
    }

    private func value<Value: Decodable>(_ command: String, _ fields: [String: Any] = [:]) throws -> Value {
        guard let value = try reply(command, fields, as: Value.self).value else {
            throw CoreError(message: "jawaban kosong untuk \(command)")
        }
        return value
    }

    private func optional<Value: Decodable>(_ command: String, _ fields: [String: Any]) throws -> Value? {
        try reply(command, fields, as: Value.self).value
    }

    private func run(_ command: String, _ fields: [String: Any]) throws {
        _ = try reply(command, fields, as: Ignored.self)
    }

    private func encode(_ formats: Formats) -> [String: String] {
        formats.mapValues { $0.base64EncodedString() }
    }

    private func decode(_ wire: [String: String]) -> Formats {
        wire.compactMapValues { Data(base64Encoded: $0) }
    }

    private func orNull(_ value: Any?) -> Any { value ?? NSNull() }

    public func list(query: String, group: Int64?, limit: Int) throws -> Listing {
        try value("list", ["query": query, "group": orNull(group), "limit": limit])
    }

    public func allGroups() throws -> [ClipGroup] { try value("all_groups") }

    public func text(_ id: Int64) throws -> String { try value("get_text", ["id": id]) }

    public func formats(_ id: Int64) throws -> Formats { decode(try value("formats", ["id": id])) }

    /// Returns nil when the copy is not kept (paused, excluded, empty or too big).
    @discardableResult
    public func record(_ formats: Formats, app: String) throws -> Int64? {
        struct Recorded: Decodable { let id: Int64? }
        let recorded: Recorded = try value("record", ["formats": encode(formats), "app": app])
        return recorded.id
    }

    public func compose(ids: [Int64], plain: Bool, transform: String?) throws -> Formats? {
        let wire: [String: String]? = try optional(
            "compose", ["ids": ids, "plain": plain, "transform": orNull(transform)])
        return wire.map(decode)
    }

    public func transforms() throws -> [String] { try value("transforms") }

    public func delete(clips: [Int64], groups: [Int64]) throws {
        try run("delete", ["clips": clips, "groups": groups])
    }

    public func setPinned(_ ids: [Int64], _ pinned: Bool) throws {
        try run("set_pinned", ["ids": ids, "pinned": pinned])
    }

    public func setTitle(_ id: Int64, _ title: String) throws {
        try run("set_title", ["id": id, "title": title])
    }

    public func editText(_ id: Int64, _ text: String) throws {
        try run("edit_text", ["id": id, "text": text])
    }

    public func setGroup(_ ids: [Int64], _ group: Int64?) throws {
        try run("set_group", ["ids": ids, "group": orNull(group)])
    }

    @discardableResult
    public func addGroup(_ name: String, parent: Int64?) throws -> Int64 {
        try value("add_group", ["name": name, "parent": orNull(parent)])
    }

    public func export(to path: String, ids: [Int64]?) throws -> Int {
        try value("export", ["path": path, "ids": orNull(ids)])
    }

    public func importFile(_ path: String) throws -> Int { try value("import", ["path": path]) }

    public func status() throws -> Status { try value("status") }

    public func setPaused(_ paused: Bool) throws { try run("set_paused", ["paused": paused]) }

    public func settings() throws -> Settings { try value("get_config") }

    public func setSettings(_ settings: Settings) throws {
        let data = try JSONEncoder().encode(settings)
        let object = try JSONSerialization.jsonObject(with: data)
        try run("set_config", ["config": object])
    }

    public func send(_ ids: [Int64]) throws { try run("send", ["ids": ids]) }

    /// Records clips from other computers; returns those to put on the clipboard.
    public func received() throws -> [Formats] {
        let wire: [[String: String]] = try value("received")
        return wire.map(decode)
    }
}
