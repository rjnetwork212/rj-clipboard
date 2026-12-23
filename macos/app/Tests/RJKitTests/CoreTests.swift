import Foundation
import Testing
@testable import RJKit

func temporaryCore() throws -> Core {
    let dir = FileManager.default.temporaryDirectory
        .appendingPathComponent("rjtest-\(UUID().uuidString)")
    return try Core(directory: dir)
}

func textFormats(_ text: String) -> Formats {
    ["UTF8_STRING": Data(text.utf8)]
}

@Test func recordsAndLists() throws {
    let core = try temporaryCore()
    let id = try core.record(textFormats("halo"), app: "com.apple.Safari")
    let listing = try core.list(query: "", group: nil, limit: 10)
    #expect(listing.clips.map(\.text) == ["halo"])
    #expect(listing.clips.first?.id == id)
    #expect(listing.clips.first?.app == "com.apple.Safari")
    let made = try core.compose(ids: [try #require(id)], plain: false, transform: nil)
    #expect(made?["UTF8_STRING"] == Data("halo".utf8))
}

@Test func settingsGroupsAndErrors() throws {
    let core = try temporaryCore()
    var settings = try core.settings()
    #expect(settings.hotkey == "<Super><Shift>v")
    settings.maxClips = 7
    settings.appPasteKeys = ["some_app_name": "ctrl+v"]
    try core.setSettings(settings)
    #expect(try core.settings() == settings)
    let group = try core.addGroup("Kerja", parent: nil)
    #expect(try core.allGroups() == [ClipGroup(id: group, name: "Kerja", parent: nil)])
    #expect(throws: CoreError.self) { try core.addGroup("  ", parent: nil) }
    #expect(try core.compose(ids: [], plain: false, transform: nil) == nil)
    #expect(try core.transforms().first == "HURUF BESAR")
}
