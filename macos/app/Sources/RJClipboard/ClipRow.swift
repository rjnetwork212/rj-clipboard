import RJKit
import SwiftUI

struct ClipRow: View {
    let clip: Clip
    /// ⌘ number, for the first ten clips
    let number: Int?
    let selected: Bool
    let core: Core

    var body: some View {
        HStack(spacing: 10) {
            leading.frame(width: 34, height: 34)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 4) {
                    if clip.pinned { Image(systemName: "pin.fill").font(.caption2) }
                    Text(Theme.headline(clip)).lineLimit(1).truncationMode(.tail)
                }
                Text(detail).font(.caption).foregroundStyle(secondary).lineLimit(1)
            }
            Spacer(minLength: 4)
            if let number {
                Text("⌘\(number)").font(.caption.monospacedDigit()).foregroundStyle(secondary)
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 5)
        .foregroundStyle(selected ? Color.white : Color.primary)
        .background(selected ? Color.accentColor : Color.clear, in: RoundedRectangle(cornerRadius: 8))
        .contentShape(Rectangle())
    }

    private var secondary: Color { selected ? .white.opacity(0.8) : .secondary }

    private var detail: String {
        let app = clip.app.isEmpty ? nil : Theme.name(app: clip.app)
        return [app, Theme.when(clip.used)].compactMap { $0 }.joined(separator: " · ")
    }

    @ViewBuilder private var leading: some View {
        if clip.kind == .image, let picture = Theme.thumbnail(clip, core: core) {
            Image(nsImage: picture).resizable().scaledToFit().clipShape(RoundedRectangle(cornerRadius: 4))
        } else if let icon = Theme.icon(app: clip.app) {
            Image(nsImage: icon).resizable().scaledToFit()
                .overlay(alignment: .bottomTrailing) {
                    if clip.kind != .text {
                        Image(systemName: Theme.symbol(clip.kind))
                            .font(.system(size: 9, weight: .bold))
                            .padding(3)
                            .background(.regularMaterial, in: Circle())
                            .foregroundStyle(.primary)
                    }
                }
        } else {
            Image(systemName: Theme.symbol(clip.kind)).font(.title3).foregroundStyle(secondary)
        }
    }
}

struct GroupRow: View {
    let group: ClipGroup
    let selected: Bool

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: "folder.fill").font(.title3)
                .foregroundStyle(selected ? Color.white : Color.accentColor)
                .frame(width: 34, height: 30)
            Text(group.name).lineLimit(1)
            Spacer()
            Image(systemName: "chevron.right").font(.caption)
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
        .foregroundStyle(selected ? Color.white : Color.primary)
        .background(selected ? Color.accentColor : Color.clear, in: RoundedRectangle(cornerRadius: 8))
        .contentShape(Rectangle())
    }
}
