import AppKit
import RJKit
import SwiftUI

struct SheetView: View {
    let kind: SheetKind
    let controller: AppController
    @State private var text = ""
    @State private var pinned = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            switch kind {
            case .preview(let clip): preview(clip)
            case .edit(let id, _):
                title("Edit Clip")
                TextEditor(text: $text).font(.body.monospaced()).frame(height: 260)
                    .border(Color.secondary.opacity(0.3))
                buttons("Simpan") { try controller.core.editText(id, text) }
            case .properties(let clip):
                title("Properti Clip")
                TextField("Judul", text: $text)
                Toggle("Sematkan (di atas, tidak dihapus otomatis)", isOn: $pinned)
                buttons("Simpan") {
                    try controller.core.setTitle(clip.id, text)
                    try controller.core.setPinned([clip.id], pinned)
                }
            case .newGroup(let clips):
                title("Grup Baru")
                TextField("Nama grup", text: $text)
                buttons("Buat") {
                    let group = try controller.core.addGroup(text, parent: controller.model.group)
                    if !clips.isEmpty { try controller.core.setGroup(clips, group) }
                }
            }
        }
        .padding(16)
        .frame(width: 380)
        .onAppear {
            switch kind {
            case .edit(_, let original): text = original
            case .properties(let clip):
                text = clip.title
                pinned = clip.pinned
            default: break
            }
        }
    }

    private func title(_ value: String) -> some View {
        Text(value).font(.headline)
    }

    private func buttons(_ confirm: String, action: @escaping () throws -> Void) -> some View {
        HStack {
            Spacer()
            Button("Batal") { controller.sheet = nil }.keyboardShortcut(.cancelAction)
            Button(confirm) {
                controller.change(action)
                controller.sheet = nil
            }
            .keyboardShortcut(.defaultAction)
        }
    }

    @ViewBuilder private func preview(_ clip: Clip) -> some View {
        let formats = (try? controller.core.formats(clip.id)) ?? [:]
        title(clip.title.isEmpty ? "Pratinjau" : clip.title)
        ScrollView {
            if !clip.text.isEmpty {
                // long enough to read; drawing megabytes would freeze the panel
                Text(String(((try? controller.core.text(clip.id)) ?? clip.text).prefix(20_000)))
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            } else if let picture = Theme.image(of: formats) {
                Image(nsImage: picture).resizable().scaledToFit()
            } else {
                Text("Format: " + formats.keys.sorted().joined(separator: ", "))
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .frame(height: 300)
        Text([clip.app.isEmpty ? nil : Theme.name(app: clip.app), Theme.when(clip.used)]
            .compactMap { $0 }.joined(separator: " · "))
            .font(.caption)
            .foregroundStyle(.secondary)
        HStack {
            Spacer()
            Button("Tutup") { controller.sheet = nil }.keyboardShortcut(.cancelAction)
        }
    }
}
