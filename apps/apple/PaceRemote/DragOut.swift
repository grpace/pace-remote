import SwiftUI
import UniformTypeIdentifiers

/// Files dragged to the edge of a computer's picture, offered to be
/// lifted into another app in Split View or Stage Manager.
///
/// UIKit starts a drag only from a touch it has watched from the start, so
/// the finger that dragged on the computer cannot carry on into another
/// app. The chip takes over: a long press on it is a real drag, and each
/// file crosses when the app it lands on asks for it. An iPhone shows one
/// app at a time and has nowhere to drop, so only an iPad asks.
struct DragChip: Identifiable {
    let id = UUID()
    let serial: UInt64
    let items: [DraggedItem]

    var title: String {
        items.count == 1 ? items[0].name : "\(items.count) Items"
    }
}

struct DragChipView: View {
    let chip: DragChip
    let session: Session
    let done: () -> Void

    var body: some View {
        HStack(spacing: Kit.s8) {
            Image(systemName: chip.items.count == 1 && chip.items[0].folder ? "folder" : "doc")
            VStack(alignment: .leading, spacing: Kit.s2) {
                Text(chip.title)
                    .kit(.label)
                    .lineLimit(1)
                Text("Hold and drag into another app.")
                    .kit(.small)
                    .foregroundStyle(Kit.muted)
            }
            Button("Close", systemImage: "xmark", action: done)
                .labelStyle(.iconOnly)
                .buttonStyle(PressStyle())
        }
        .padding(Kit.s12)
        .frame(maxWidth: 320)
        .background(Kit.surface, in: Kit.continuous(Kit.radiusPanel))
        .overlay(Kit.continuous(Kit.radiusPanel).strokeBorder(Kit.borderStrong, lineWidth: Kit.border1))
        .overlay(DragHandle(chip: chip, session: session, done: done))
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(chip.title), from the computer. Hold and drag into another app.")
    }
}

/// The part UIKit lifts.
private struct DragHandle: UIViewRepresentable {
    let chip: DragChip
    let session: Session
    let done: () -> Void

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> UIView {
        let view = UIView()
        view.backgroundColor = .clear
        view.addInteraction(UIDragInteraction(delegate: context.coordinator))
        return view
    }

    func updateUIView(_ view: UIView, context: Context) {
        context.coordinator.chip = chip
        context.coordinator.session = session
        context.coordinator.done = done
    }

    final class Coordinator: NSObject, UIDragInteractionDelegate {
        var chip: DragChip?
        var session: Session?
        var done: (() -> Void)?

        func dragInteraction(_ interaction: UIDragInteraction, itemsForBeginning s: UIDragSession) -> [UIDragItem] {
            guard let chip, let session else { return [] }
            return chip.items.enumerated().map { index, item in
                UIDragItem(itemProvider: Self.provider(item, index: UInt32(index), serial: chip.serial, session: session))
            }
        }

        func dragInteraction(_ interaction: UIDragInteraction, session s: UIDragSession, didEndWith operation: UIDropOperation) {
            if operation != .cancel { done?() }
        }

        /// A file that comes from the computer when the app it lands on
        /// asks for it, off the main thread.
        private static func provider(_ item: DraggedItem, index: UInt32, serial: UInt64, session: Session) -> NSItemProvider {
            let provider = NSItemProvider()
            // The name it is saved under here, never the host's own words.
            provider.suggestedName = item.fileName
            let type: UTType = item.folder
                ? .folder
                : UTType(filenameExtension: (item.fileName as NSString).pathExtension) ?? .data
            provider.registerFileRepresentation(forTypeIdentifier: type.identifier, fileOptions: [], visibility: .all) { finish in
                let progress = Progress(totalUnitCount: -1)
                DispatchQueue.global(qos: .userInitiated).async {
                    let folder = FileManager.default.temporaryDirectory
                        .appendingPathComponent("dragged-\(UUID().uuidString)", isDirectory: true)
                    do {
                        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                    } catch {
                        finish(nil, false, error)
                        return
                    }
                    let fetched = session.dragFetch(serial: serial, index: index, folder: folder.path)
                    if let path = fetched.path {
                        finish(URL(fileURLWithPath: path), false, nil)
                    } else {
                        finish(nil, false, NSError(
                            domain: "PaceRemote", code: 1,
                            userInfo: [NSLocalizedDescriptionKey: fetched.error ?? "It didn't arrive."]))
                    }
                }
                return progress
            }
            return provider
        }
    }
}
