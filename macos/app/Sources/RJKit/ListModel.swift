import Foundation
import Observation

public enum Row: Equatable, Identifiable {
    case group(ClipGroup)
    case clip(Clip)

    public var id: String {
        switch self {
        case .group(let g): "g\(g.id)"
        case .clip(let c): "c\(c.id)"
        }
    }
}

/// What the panel lists and which rows are chosen.
@Observable public final class ListModel {
    public static let limit = 200

    @ObservationIgnored public let core: Core
    public var query = "" {
        didSet { if query != oldValue { reload() } }
    }
    public private(set) var group: Int64?
    public private(set) var path: [String] = []
    public private(set) var rows: [Row] = []
    public private(set) var selection: Set<Int> = []
    public private(set) var cursor = 0
    /// The last thing that went wrong, or what was just done.
    public var message: String?

    public init(core: Core) {
        self.core = core
        reload()
    }

    public func attempt(_ work: () throws -> Void) {
        do { try work() } catch { message = error.localizedDescription }
    }

    /// `keep` keeps the same rows selected when they are still listed.
    public func reload(keep: Bool = false) {
        let chosen = keep ? Set(selection.compactMap { rows.indices.contains($0) ? rows[$0].id : nil }) : []
        let current = keep && rows.indices.contains(cursor) ? rows[cursor].id : nil
        attempt {
            let listing = try core.list(query: query, group: group, limit: Self.limit)
            rows = listing.groups.map(Row.group) + listing.clips.map(Row.clip)
            path = listing.path
        }
        selection = Set(rows.indices.filter { chosen.contains(rows[$0].id) })
        let firstClip = rows.firstIndex { if case .clip = $0 { true } else { false } }
        cursor = rows.firstIndex { $0.id == current } ?? selection.min() ?? firstClip ?? 0
        if selection.isEmpty, !rows.isEmpty { selection = [cursor] }
    }

    public var currentRow: Row? { rows.indices.contains(cursor) ? rows[cursor] : nil }

    public var currentClip: Clip? {
        if case .clip(let c) = currentRow { c } else { nil }
    }

    public var selectedClipIDs: [Int64] {
        selection.sorted().compactMap {
            if rows.indices.contains($0), case .clip(let c) = rows[$0] { c.id } else { nil }
        }
    }

    private var selectedGroupIDs: [Int64] {
        selection.sorted().compactMap {
            if rows.indices.contains($0), case .group(let g) = rows[$0] { g.id } else { nil }
        }
    }

    public func move(_ delta: Int) {
        guard !rows.isEmpty else { return }
        cursor = min(max(cursor + delta, 0), rows.count - 1)
        selection = [cursor]
    }

    public func click(_ index: Int, command: Bool, shift: Bool) {
        guard rows.indices.contains(index) else { return }
        if command {
            if selection.remove(index) == nil { selection.insert(index) }
        } else if shift {
            selection = Set(min(cursor, index)...max(cursor, index))
            return  // the anchor stays
        } else {
            selection = [index]
        }
        cursor = index
    }

    /// The clip with number `index` (0 is ⌘1), not counting groups.
    public func quick(_ index: Int) -> Int64? {
        let clips = rows.compactMap { if case .clip(let c) = $0 { c.id } else { nil } }
        return clips.indices.contains(index) ? clips[index] : nil
    }

    /// Clears the search. False when there was nothing to clear.
    public func escape() -> Bool {
        guard !query.isEmpty else { return false }
        query = ""
        return true
    }

    public func open(_ group: Int64?) {
        self.group = group
        message = nil
        if query.isEmpty { reload() } else { query = "" }
    }

    public func goUp() {
        guard let group else { return }
        attempt { open(try core.allGroups().first { $0.id == group }?.parent) }
    }

    public func deleteSelected() {
        let position = cursor
        attempt { try core.delete(clips: selectedClipIDs, groups: selectedGroupIDs) }
        selection = []
        reload()
        cursor = min(position, max(rows.count - 1, 0))
        selection = rows.isEmpty ? [] : [cursor]
    }

    public func moveSelected(to group: Int64?) {
        attempt { try core.setGroup(selectedClipIDs, group) }
        reload()
    }

    public func togglePin() {
        let pinned = currentClip?.pinned ?? false
        attempt { try core.setPinned(selectedClipIDs, !pinned) }
        reload(keep: true)
    }
}
