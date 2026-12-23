import AppKit
import RJKit
import SwiftUI
import UniformTypeIdentifiers

@MainActor
func makeSettingsWindow(controller: AppController) -> NSWindow {
    let window = NSWindow(contentViewController: NSHostingController(rootView: SettingsView(controller: controller)))
    window.title = "Pengaturan RJ Clipboard"
    window.styleMask = [.titled, .closable]
    window.isReleasedWhenClosed = false
    window.center()
    return window
}

/// Changes apply on "Simpan": applying while typing would, for example, prune
/// the history down to "5" on the way to "500".
struct SettingsView: View {
    let controller: AppController
    @State private var draft: RJKit.Settings
    @State private var peers: String
    @State private var login: Bool
    @State private var trusted = Paster.trusted
    @State private var note: String?
    @State private var recorder: Any?

    init(controller: AppController) {
        self.controller = controller
        _draft = State(initialValue: controller.settings)
        _peers = State(initialValue: controller.settings.syncPeers.joined(separator: ", "))
        _login = State(initialValue: controller.startsAtLogin)
    }

    private var changed: Bool {
        var new = draft
        new.syncPeers = list(peers)
        return new != controller.settings
    }

    var body: some View {
        VStack(spacing: 0) {
            TabView {
                general.tabItem { Label("Umum", systemImage: "gearshape") }
                shortcut.tabItem { Label("Pintasan", systemImage: "keyboard") }
                privacy.tabItem { Label("Privasi", systemImage: "hand.raised") }
                sync.tabItem { Label("Sinkronisasi", systemImage: "arrow.triangle.2.circlepath") }
            }
            .padding(.top, 8)
            Divider()
            HStack {
                Text(note ?? "").font(.callout).foregroundStyle(.secondary).lineLimit(3)
                Spacer()
                Button("Batalkan") { revert() }.disabled(!changed)
                Button("Simpan") { apply() }.keyboardShortcut(.defaultAction).disabled(!changed)
            }
            .padding(12)
        }
        .frame(width: 520, height: 470)
        .onReceive(NotificationCenter.default.publisher(for: NSWindow.didBecomeKeyNotification)) { _ in
            trusted = Paster.trusted
            // settings may have changed while the window was closed
            if !changed { revert() }
        }
        .onDisappear { stopRecording() }
    }

    private var general: some View {
        Form {
            Section("Riwayat") {
                TextField("Jumlah maksimum clip (0 = tak terbatas)", value: $draft.maxClips, format: .number)
                TextField("Hapus setelah sekian hari (0 = tidak)", value: $draft.expireDays, format: .number)
            }
            Section("Perilaku") {
                Toggle(
                    "Tempel otomatis ke aplikasi sebelumnya",
                    isOn: Binding(
                        get: { !draft.pasteKeys.isEmpty }, set: { draft.pasteKeys = $0 ? "ctrl+v" : "" }))
                Toggle("Tempel dengan satu klik", isOn: $draft.singleClickPaste)
                Toggle("Jendela muncul di posisi mouse", isOn: $draft.followMouse)
                Toggle(
                    "Jalankan saat login",
                    isOn: Binding(
                        get: { login },
                        set: {
                            note = controller.setStartsAtLogin($0)
                            login = controller.startsAtLogin
                        }))
            }
        }
        .formStyle(.grouped)
    }

    private static let panelKeys: [(keys: String, what: String)] = [
        ("↩ / ⇧↩", "Tempel / teks polos"), ("⌘1 … ⌘0", "Tempel clip 1–10"),
        ("⌘Y", "Lihat"), ("⌘E", "Edit teks"), ("⌘I", "Properti"), ("⌘P", "Sematkan"),
        ("⌘⌫", "Hapus"), ("esc", "Kosongkan cari, tutup"),
    ]

    private var shortcut: some View {
        Form {
            Section("Pembuka riwayat") {
                LabeledContent("Pintasan global") {
                    HStack {
                        Text(Shortcut(accelerator: draft.hotkey)?.symbols ?? draft.hotkey)
                            .font(.title3.monospaced())
                        Button(recorder == nil ? "Rekam" : "Tekan tombol… (Esc batal)") {
                            recorder == nil ? record() : stopRecording()
                        }
                    }
                }
            }
            Section("Di dalam jendela") {
                ForEach(Self.panelKeys, id: \.keys) { entry in
                    LabeledContent(entry.what) { Text(entry.keys).monospaced() }
                }
            }
        }
        .formStyle(.grouped)
    }

    private var privacy: some View {
        Form {
            Section("Izin") {
                LabeledContent("Aksesibilitas (untuk tempel otomatis)") {
                    if trusted {
                        Label("Diizinkan", systemImage: "checkmark.circle.fill").foregroundStyle(.green)
                    } else {
                        Button("Izinkan…") { Paster.requestAccess() }
                    }
                }
            }
            Section("Aplikasi yang tidak direkam") {
                ForEach(draft.excludeApps, id: \.self) { id in
                    LabeledContent(Theme.name(app: id)) {
                        Button("Hapus") { draft.excludeApps.removeAll { $0 == id } }
                    }
                }
                Button("Tambah Aplikasi…") { addApp() }
                Text("Password manager yang menandai salinannya sebagai rahasia sudah diabaikan.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
    }

    private var sync: some View {
        Form {
            Section("Komputer lain di jaringan lokal") {
                SecureField("Kata sandi bersama (min. 16)", text: $draft.syncPassword)
                TextField("Kirim otomatis ke (host[:port], pisahkan koma)", text: $peers)
                Toggle("Terima clip dari komputer lain", isOn: $draft.syncListen)
                Toggle("Clip diterima langsung masuk clipboard", isOn: $draft.syncSetClipboard)
                TextField("Port", value: $draft.syncPort, format: .number.grouping(.never))
            }
            Text("Jam kedua komputer harus selisih kurang dari 2 menit. Pakai hanya di jaringan tepercaya.")
                .font(.caption)
                .foregroundStyle(.secondary)
        }
        .formStyle(.grouped)
    }

    private func list(_ text: String) -> [String] {
        text.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
    }

    private func revert() {
        draft = controller.settings
        peers = draft.syncPeers.joined(separator: ", ")
    }

    private func apply() {
        stopRecording()
        draft.syncPeers = list(peers)
        draft.maxClips = min(max(draft.maxClips, 0), 100_000)
        draft.expireDays = min(max(draft.expireDays, 0), 36_500)
        draft.syncPort = min(max(draft.syncPort, 1), 65_535)
        note = controller.save(draft) ?? "Tersimpan."
    }

    private func record() {
        recorder = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
            MainActor.assumeIsolated {
                if event.keyCode == 53 {
                    stopRecording()
                } else if let shortcut = Shortcut(keyCode: event.keyCode, flags: event.modifierFlags) {
                    draft.hotkey = shortcut.accelerator
                    stopRecording()
                } else {
                    note = "Pakai ⌃, ⌥, atau ⌘ (atau F1–F12)."
                }
            }
            return nil
        }
    }

    private func stopRecording() {
        recorder.map(NSEvent.removeMonitor)
        recorder = nil
    }

    private func addApp() {
        let open = NSOpenPanel()
        open.directoryURL = URL(fileURLWithPath: "/Applications")
        open.allowedContentTypes = [.application]
        guard open.runModal() == .OK, let url = open.url,
            let id = Bundle(url: url)?.bundleIdentifier, !draft.excludeApps.contains(id)
        else { return }
        draft.excludeApps.append(id)
    }
}
