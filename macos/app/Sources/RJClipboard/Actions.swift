import AppKit
import Observation
import RJKit
import ServiceManagement
import UniformTypeIdentifiers

/// The dialog on top of the panel.
enum SheetKind: Identifiable {
    case preview(Clip)
    case edit(id: Int64, text: String)
    case properties(Clip)
    case newGroup(clips: [Int64])

    var id: String {
        switch self {
        case .preview(let c): "preview\(c.id)"
        case .edit(let id, _): "edit\(id)"
        case .properties(let c): "properties\(c.id)"
        case .newGroup: "group"
        }
    }
}

/// Ties the core, the pasteboard, the shortcut and the windows together.
@MainActor @Observable
final class AppController {
    let core: Core
    let model: ListModel
    var sheet: SheetKind?
    private(set) var settings: RJKit.Settings
    private(set) var status: Status
    private(set) var groups: [ClipGroup] = []
    private(set) var needsAccess = false
    /// Bumped each time the panel opens, so the view can focus the search field.
    private(set) var openings = 0
    private(set) var hotkeyError: String?

    @ObservationIgnored var onStatusChange: () -> Void = {}
    @ObservationIgnored private var monitor: Monitor!
    @ObservationIgnored private let hotkey = Hotkey()
    @ObservationIgnored private var panel: PanelController!
    @ObservationIgnored private var settingsWindow: NSWindow?
    @ObservationIgnored private var timer: Timer?

    var paused: Bool { status.paused }
    var shortcutSymbols: String? { Shortcut(accelerator: settings.hotkey)?.symbols }

    init() throws {
        let environment = ProcessInfo.processInfo.environment
        // the two overrides keep test runs away from real history and clipboard
        let directory =
            environment["RJ_CLIPBOARD_DIR"].map { URL(fileURLWithPath: $0) }
            ?? FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("rj-clipboard")
        let pasteboard =
            environment["RJ_CLIPBOARD_PASTEBOARD"].map { NSPasteboard(name: .init($0)) } ?? .general
        core = try Core(directory: directory)
        model = ListModel(core: core)
        settings = try core.settings()
        status = try core.status()
        monitor = Monitor(pasteboard: pasteboard) { [weak self] formats, app in
            MainActor.assumeIsolated { self?.copied(formats, from: app) }
        }
        panel = PanelController(controller: self)
    }

    func start() {
        monitor.start()
        registerShortcut()
        let timer = Timer(timeInterval: 1, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.tick() }
        }
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    private func copied(_ formats: Formats, from app: String) {
        // our own settings fields must not end up in the history
        if app == Bundle.main.bundleIdentifier { return }
        model.attempt { try core.record(formats, app: app) }
        if panel.isVisible { model.reload(keep: true) }
    }

    /// Clips sent by other computers.
    private func tick() {
        model.attempt {
            let incoming = try core.received()
            incoming.last.map { monitor.write($0) }
        }
        let version = status.version
        refreshStatus()
        if status.version != version, panel.isVisible { model.reload(keep: true) }
    }

    func refreshStatus() {
        model.attempt {
            let new = try core.status()
            if new != status {
                status = new
                onStatusChange()
            }
        }
    }

    /// Reload after anything that changes clips or groups.
    func reload(keep: Bool = true) {
        model.attempt { groups = try core.allGroups() }
        model.reload(keep: keep)
        refreshStatus()
    }

    // MARK: windows

    private func registerShortcut() {
        hotkeyError = nil
        guard let shortcut = Shortcut(accelerator: settings.hotkey) else {
            hotkeyError = "Pintasan \(settings.hotkey) tidak dikenal."
            return
        }
        let registered = hotkey.register(shortcut) { [weak self] in
            MainActor.assumeIsolated { self?.togglePanel() }
        }
        if !registered { hotkeyError = "Pintasan \(shortcut.symbols) dipakai aplikasi lain." }
    }

    func togglePanel() {
        if panel.isVisible { panel.close() } else { showPanel() }
    }

    func showPanel() {
        model.message = nil
        needsAccess = needsAccess && !Paster.trusted
        sheet = nil
        if !model.query.isEmpty { model.query = "" }
        model.open(nil)
        reload(keep: false)
        panel.show(atPointer: settings.followMouse)
        // the field can only take the keyboard once the panel is on screen
        DispatchQueue.main.async { [weak self] in self?.openings += 1 }
    }

    func closePanel() { panel.close() }

    func showSettings() {
        panel.close()
        if settingsWindow == nil {
            settingsWindow = makeSettingsWindow(controller: self)
        }
        NSApp.activate(ignoringOtherApps: true)
        settingsWindow?.makeKeyAndOrderFront(nil)
    }

    // MARK: actions

    func togglePause() {
        model.attempt { try core.setPaused(!paused) }
        refreshStatus()
    }

    /// Enter or a click: open the group, or paste what is selected.
    func activate(plain: Bool = false, transform: String? = nil) {
        if case .group(let group) = model.currentRow {
            model.open(group.id)
            return
        }
        paste(model.selectedClipIDs, plain: plain, transform: transform)
    }

    func quick(_ index: Int) {
        if let id = model.quick(index) { paste([id], plain: false, transform: nil) }
    }

    private func paste(_ ids: [Int64], plain: Bool, transform: String?) {
        model.attempt {
            guard let formats = try core.compose(ids: ids, plain: plain, transform: transform) else {
                if !ids.isEmpty { model.message = "Tidak ada yang bisa ditempel." }
                return
            }
            monitor.write(formats)
            switch PasteOutcome(autoPaste: !settings.pasteKeys.isEmpty, trusted: Paster.trusted) {
            case .paste:
                panel.close()
                // give the panel time to leave before the keys arrive
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.12) { Paster.paste() }
            case .copied:
                panel.close()
            case .copiedNeedsAccess:
                needsAccess = true  // the panel stays to say so
                model.reload(keep: true)
            }
        }
    }

    func perform(_ command: PanelCommand) {
        switch command {
        case .up: model.move(-1)
        case .down: model.move(1)
        case .escape: if !model.escape() { panel.close() }
        case .goUp: model.goUp()
        case .delete: delete()
        case .preview: if let c = model.currentClip { sheet = .preview(c) }
        case .edit: edit()
        case .properties: if let c = model.currentClip { sheet = .properties(c) }
        case .pin: model.togglePin()
        case .settings: showSettings()
        case .paste(let plain): activate(plain: plain)
        case .quick(let index): quick(index)
        }
    }

    func delete() {
        model.deleteSelected()
        reload()
    }

    func edit() {
        guard let clip = model.currentClip, !clip.text.isEmpty else { return }
        model.attempt { sheet = .edit(id: clip.id, text: try core.text(clip.id)) }
    }

    func change(_ work: () throws -> Void) {
        model.attempt(work)
        reload()
    }

    func send() {
        model.attempt {
            try core.send(model.selectedClipIDs)
            model.message = "Mengirim…"
        }
    }

    func export(_ ids: [Int64]?) {
        let save = NSSavePanel()
        save.nameFieldStringValue = "rj-clipboard-ekspor.json"
        save.message = "File berisi isi clip tanpa enkripsi."
        panel.close()
        NSApp.activate(ignoringOtherApps: true)
        guard save.runModal() == .OK, let url = save.url else { return }
        report { "\(try core.export(to: url.path, ids: ids)) clip diekspor." }
    }

    func importClips() {
        let open = NSOpenPanel()
        open.allowedContentTypes = [.json]
        panel.close()
        NSApp.activate(ignoringOtherApps: true)
        guard open.runModal() == .OK, let url = open.url else { return }
        report { "\(try core.importFile(url.path)) clip diimpor." }
    }

    /// For actions whose window has already closed.
    private func report(_ work: () throws -> String) {
        let alert = NSAlert()
        do { alert.messageText = try work() } catch {
            alert.messageText = "Gagal"
            alert.informativeText = error.localizedDescription
        }
        reload()
        alert.runModal()
    }

    // MARK: settings

    /// Returns what went wrong, nil when saved.
    func save(_ new: RJKit.Settings) -> String? {
        do {
            if new.hotkey != settings.hotkey, Shortcut(accelerator: new.hotkey) == nil {
                return "Pintasan harus memakai ⌃, ⌥, atau ⌘ (atau F1–F12)."
            }
            try core.setSettings(new)
            settings = new
        } catch {
            return error.localizedDescription
        }
        registerShortcut()
        reload()
        return hotkeyError ?? status.syncError
    }

    var startsAtLogin: Bool { SMAppService.mainApp.status == .enabled }

    func setStartsAtLogin(_ on: Bool) -> String? {
        do {
            if on {
                try SMAppService.mainApp.register()
            } else {
                try SMAppService.mainApp.unregister()
            }
            return nil
        } catch {
            return "Tidak bisa mengubah mulai saat login: \(error.localizedDescription)"
        }
    }
}
