import Foundation
import Testing
@testable import RJKit

/// Clips, newest first: "gamma", "beta", "alpha".
private func model() throws -> ListModel {
    let core = try temporaryCore()
    for text in ["alpha", "beta", "gamma"] {
        try core.record(textFormats(text), app: "")
        Thread.sleep(forTimeInterval: 0.002)
    }
    return ListModel(core: core)
}

private func texts(_ m: ListModel) -> [String] {
    m.rows.compactMap { if case .clip(let c) = $0 { c.text } else { nil } }
}

@Test func newestFirstAndArrows() throws {
    let m = try model()
    #expect(texts(m) == ["gamma", "beta", "alpha"])
    #expect(m.selection == [0])
    m.move(1)
    m.move(5)
    #expect(m.cursor == 2 && m.selection == [2])
    m.move(-9)
    #expect(m.cursor == 0)
}

@Test func commandAndShiftClickSelect() throws {
    let m = try model()
    m.click(2, command: true, shift: false)
    #expect(m.selection == [0, 2])
    m.click(2, command: true, shift: false)
    #expect(m.selection == [0])
    m.click(0, command: false, shift: false)
    m.click(2, command: false, shift: true)
    #expect(m.selection == [0, 1, 2])
    #expect(m.selectedClipIDs.count == 3)
}

@Test func quickSkipsGroups() throws {
    let m = try model()
    try m.core.addGroup("Kerja", parent: nil)
    m.reload()
    #expect(m.rows.count == 4)
    #expect(try m.quick(0).map(m.core.text) == "gamma")
    #expect(m.quick(3) == nil)
}

@Test func escapeClearsSearchFirst() throws {
    let m = try model()
    m.query = "bet"
    #expect(texts(m) == ["beta"])
    #expect(m.escape())
    #expect(m.query.isEmpty && texts(m).count == 3)
    #expect(!m.escape())
}

@Test func deleteKeepsCursorNear() throws {
    let m = try model()
    m.move(1)
    m.deleteSelected()
    #expect(texts(m) == ["gamma", "alpha"])
    #expect(m.cursor == 1 && m.selection == [1])
}

@Test func enterGroupAndGoUp() throws {
    let m = try model()
    let group = try m.core.addGroup("Kerja", parent: nil)
    m.open(group)
    #expect(m.path == ["Kerja"] && texts(m).isEmpty)
    #expect(m.escape() == false)
    m.goUp()
    #expect(m.group == nil && texts(m).count == 3)
}

@Test func moveToGroup() throws {
    let m = try model()
    let group = try m.core.addGroup("Kerja", parent: nil)
    m.reload()
    m.click(1, command: false, shift: false)  // "gamma", after the group row
    m.moveSelected(to: group)
    #expect(texts(m) == ["beta", "alpha"])
    m.open(group)
    #expect(texts(m) == ["gamma"])
}

@Test func pinMovesToTop() throws {
    let m = try model()
    m.move(2)
    m.togglePin()
    #expect(texts(m) == ["alpha", "gamma", "beta"])
    #expect(m.cursor == 0, "the selection follows the pinned clip")
}

/// Shortcut then Enter pastes the newest clip, whether or not groups exist.
@Test func startsOnTheNewestClipNotOnAGroup() throws {
    let m = try model()
    let group = try m.core.addGroup("Kerja", parent: nil)
    m.reload()
    #expect(m.currentClip?.text == "gamma" && m.selection == [1])
    m.move(-1)
    #expect(m.currentRow == .group(try #require(try m.core.allGroups().first { $0.id == group })))
}
