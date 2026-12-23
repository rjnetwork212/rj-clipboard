import AppKit
import RJKit
import SwiftUI

struct PanelView: View {
    @Bindable var controller: AppController
    @FocusState private var searching: Bool

    private var model: ListModel { controller.model }

    var body: some View {
        @Bindable var model = controller.model
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
                TextField("Cari…  (/regex)", text: $model.query)
                    .textFieldStyle(.plain)
                    .font(.title3)
                    .focused($searching)
                actionsMenu
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            groupBar
            banners
            Divider()
            list
            Divider()
            footer
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(.regularMaterial)
        .ignoresSafeArea()
        .onAppear { searching = true }
        .onChange(of: controller.openings) { searching = true }
        .sheet(item: $controller.sheet, onDismiss: { searching = true }) { kind in
            SheetView(kind: kind, controller: controller)
        }
    }

    // MARK: header

    private var actionsMenu: some View {
        Menu {
            Button("Impor…") { controller.importClips() }
            Button("Ekspor Semua…") { controller.export(nil) }
            Divider()
            Button(controller.paused ? "Lanjutkan Perekaman" : "Jeda Perekaman") { controller.togglePause() }
            Button("Pengaturan…  ⌘,") { controller.showSettings() }
            Button("Keluar") { NSApp.terminate(nil) }
        } label: {
            Image(systemName: "ellipsis.circle")
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .fixedSize()
    }

    private var groupBar: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                chip("Semua", id: nil)
                ForEach(controller.groups) { chip($0.name, id: $0.id) }
                Button {
                    controller.sheet = .newGroup(clips: [])
                } label: {
                    Image(systemName: "plus")
                }
                .buttonStyle(.borderless)
                .help("Grup baru")
            }
            .padding(.horizontal, 14)
            .padding(.bottom, 8)
        }
    }

    private func chip(_ title: String, id: Int64?) -> some View {
        let chosen = model.group == id
        return Button(title) { model.open(id) }
            .buttonStyle(.plain)
            .font(.callout)
            .padding(.horizontal, 10)
            .padding(.vertical, 3)
            .foregroundStyle(chosen ? Color.white : Color.primary)
            .background(chosen ? Color.accentColor : Color.primary.opacity(0.08), in: Capsule())
    }

    @ViewBuilder private var banners: some View {
        if controller.needsAccess {
            banner("Sudah disalin — tekan ⌘V. Agar ditempel otomatis, izinkan Aksesibilitas.", "hand.raised") {
                Button("Buka Pengaturan") { Paster.requestAccess() }
            }
        }
        if let error = controller.status.configError {
            banner("Pengaturan rusak, perekaman dijeda dan tidak ada yang dihapus. \(error)", "exclamationmark.triangle")
        } else if controller.paused {
            banner("Perekaman dijeda.", "pause.circle") { Button("Lanjutkan") { controller.togglePause() } }
        }
        if let error = controller.hotkeyError ?? controller.status.syncError {
            banner(error, "exclamationmark.triangle")
        }
    }

    private func banner(_ text: String, _ symbol: String) -> some View {
        banner(text, symbol) { EmptyView() }
    }

    private func banner(_ text: String, _ symbol: String, @ViewBuilder action: () -> some View) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: symbol)
            Text(text).font(.callout).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
            action().controlSize(.small)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 7)
        .background(Color.orange.opacity(0.16))
    }

    // MARK: list

    private var list: some View {
        ScrollViewReader { scroller in
            ScrollView {
                LazyVStack(spacing: 2) {
                    let numbers = clipNumbers
                    ForEach(Array(model.rows.enumerated()), id: \.element.id) { index, row in
                        rowView(row, at: index, number: numbers[row.id])
                            .id(row.id)
                    }
                }
                .padding(6)
            }
            .overlay { if model.rows.isEmpty { emptyState } }
            .onChange(of: model.cursor) {
                if model.rows.indices.contains(model.cursor) {
                    scroller.scrollTo(model.rows[model.cursor].id)
                }
            }
        }
    }

    private var clipNumbers: [String: Int] {
        var numbers: [String: Int] = [:]
        for row in model.rows {
            guard case .clip = row else { continue }
            numbers[row.id] = (numbers.count + 1) % 10
            if numbers.count == 10 { break }
        }
        return numbers
    }

    private func rowView(_ row: Row, at index: Int, number: Int?) -> some View {
        let selected = model.selection.contains(index)
        return Group {
            switch row {
            case .group(let group): GroupRow(group: group, selected: selected)
            case .clip(let clip):
                ClipRow(clip: clip, number: number, selected: selected, core: controller.core)
            }
        }
        .onTapGesture {
            let flags = NSEvent.modifierFlags
            let extends = flags.contains(.command) || flags.contains(.shift)
            // a second click on the chosen row pastes it, as a double click would
            let second = NSApp.currentEvent?.clickCount == 2
            model.click(index, command: flags.contains(.command), shift: flags.contains(.shift))
            if !extends, controller.settings.singleClickPaste || second { controller.activate() }
        }
        .contextMenu { rowMenu(row, at: index) }
    }

    /// Right-clicking outside the selection acts on that row alone.
    private func on(_ index: Int, _ action: () -> Void) {
        if !model.selection.contains(index) { model.click(index, command: false, shift: false) }
        action()
    }

    @ViewBuilder private func rowMenu(_ row: Row, at index: Int) -> some View {
        switch row {
        case .group(let group):
            Button("Buka") { model.open(group.id) }
            Button("Hapus Grup") { on(index) { controller.delete() } }
        case .clip(let clip):
            Button("Tempel  ↩") { on(index) { controller.activate() } }
            Button("Tempel Teks Polos  ⇧↩") { on(index) { controller.activate(plain: true) } }
            Menu("Tempel Khusus") {
                ForEach((try? controller.core.transforms()) ?? [], id: \.self) { name in
                    Button(name) { on(index) { controller.activate(transform: name) } }
                }
            }
            Divider()
            Button("Lihat  ⌘Y") { controller.sheet = .preview(clip) }
            if !clip.text.isEmpty {
                Button("Edit Teks  ⌘E") { on(index) { controller.edit() } }
            }
            Button("Properti  ⌘I") { controller.sheet = .properties(clip) }
            Button(clip.pinned ? "Lepas Sematan  ⌘P" : "Sematkan  ⌘P") { on(index) { model.togglePin() } }
            Menu("Pindah ke Grup") {
                Button("Tanpa Grup") { on(index) { controller.change { model.moveSelected(to: nil) } } }
                ForEach(controller.groups) { group in
                    Button(group.name) { on(index) { controller.change { model.moveSelected(to: group.id) } } }
                }
                Divider()
                Button("Grup Baru…") { on(index) { controller.sheet = .newGroup(clips: model.selectedClipIDs) } }
            }
            if !controller.settings.syncPeers.isEmpty {
                Button("Kirim ke Komputer Lain") { on(index) { controller.send() } }
            }
            Button("Ekspor yang Dipilih…") { on(index) { controller.export(model.selectedClipIDs) } }
            Divider()
            Button("Hapus  ⌘⌫") { on(index) { controller.delete() } }
        }
    }

    private var emptyState: some View {
        VStack(spacing: 8) {
            Image(systemName: model.query.isEmpty ? "doc.on.clipboard" : "magnifyingglass")
                .font(.system(size: 34))
            Text(model.query.isEmpty ? "Belum ada clip" : "Tidak ada yang cocok").font(.headline)
            if model.query.isEmpty { Text("Salin sesuatu, lalu muncul di sini.").font(.callout) }
        }
        .foregroundStyle(.secondary)
    }

    private var footer: some View {
        HStack(spacing: 12) {
            if let message = model.message {
                Text(message).lineLimit(2)
            } else {
                Text("↩ Tempel")
                Text("⇧↩ Teks polos")
                Text("⌘Y Lihat")
                Text("esc Tutup")
            }
            Spacer()
        }
        .font(.caption)
        .foregroundStyle(.secondary)
        .padding(.horizontal, 14)
        .padding(.vertical, 7)
    }
}
