import SwiftUI

/// The palette on a tablet, from the sidebar's search field or Command K:
/// everything that can be opened or done, found by a few letters of its
/// name. Return does the first.
struct PaletteView: View {
    @ObservedObject var workspace: Workspace
    @ObservedObject var model: AppModel
    @Environment(\.dismiss) private var dismiss
    @State private var query = ""
    @FocusState private var focused: Bool

    private struct Item: Identifiable {
        let id: String
        let label: String
        /// What it is, or why it can't be done, at the right.
        var note = ""
        var symbol = ""
        var row: SidebarRow?
        var enabled = true
        let act: () -> Void
    }

    private var items: [Item] {
        let words = placeWords()
        let rows = workspace.computers.sections.flatMap(\.rows)
        var all: [Item] = rows.map { row in
            Item(id: "open \(row.name)", label: row.label, note: row.status, row: row) {
                workspace.perform(row.press, on: row.name)
            }
        }
        for row in rows {
            guard let host = model.hosts.first(where: { $0.name == row.name }) else { continue }
            let shell = model.shell(of: host)
            all.append(
                Item(id: "terminal \(row.name)", label: "Terminal on \(row.label)", note: shell.why ?? "", symbol: "terminal",
                    enabled: shell.why == nil) { workspace.showTerminal(member: host.name, port: shell.port) })
            all.append(
                Item(id: "files \(row.name)", label: "Files on \(row.label)", note: shell.why ?? "", symbol: "folder",
                    enabled: shell.why == nil) { workspace.openFiles(member: host.name, port: shell.port) })
        }
        for place in Place.allCases {
            all.append(Item(id: "go \(place.name)", label: place.name, symbol: place.symbol) { workspace.go(place) })
        }
        if workspace.view.screens >= 2 {
            all.append(Item(id: "side", label: words.sideBySide, symbol: "square.split.2x1") { workspace.showSideBySide() })
        }
        let flows: [(FlowEntry?, String)] = [
            (model.fleetMenu?.add, "plus"), (model.fleetMenu?.recovery, "key"),
            (model.fleetMenu?.guest, "person.crop.circle.badge.plus"),
        ]
        for case let (entry?, symbol) in flows {
            all.append(
                Item(id: "flow \(entry.label)", label: entry.label, note: entry.enabled ? "" : entry.why, symbol: symbol,
                    enabled: entry.enabled) { model.start(entry.flow) })
        }
        let running = runningWords(host: nil)
        all.append(Item(id: "running", label: running.everywhere, symbol: "square.stack.3d.up") { workspace.keptEverywhere() })
        let q = query.trimmingCharacters(in: .whitespaces)
        guard !q.isEmpty else { return all }
        // Each word typed is somewhere in it; what starts with it is first.
        let parts = q.split(separator: " ")
        let found = all.filter { item in parts.allSatisfy { item.label.localizedCaseInsensitiveContains($0) } }
        let first = found.filter { $0.label.lowercased().hasPrefix(q.lowercased()) }
        return first + found.filter { item in !first.contains { $0.id == item.id } }
    }

    var body: some View {
        let items = items
        VStack(spacing: 0) {
            HStack(spacing: Kit.s12) {
                Image(systemName: "magnifyingglass").font(.system(size: Kit.iconTouch, weight: .regular))
                    .foregroundStyle(Kit.muted)
                TextField("", text: $query, prompt: Text(placeWords().find).foregroundStyle(Kit.faint))
                    .font(TypeStyle.body.font)
                    .foregroundStyle(Kit.text)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .submitLabel(.go)
                    .focused($focused)
                    .onSubmit { if let first = items.first(where: \.enabled) { choose(first) } }
                    .accessibilityLabel(placeWords().find)
                Button { dismiss() } label: { Image(systemName: "xmark") }
                    .buttonStyle(IconButtonStyle(muted: true))
                    .accessibilityLabel("Close")
                    .keyboardShortcut(.cancelAction)
            }
            .padding(.leading, Kit.s16)
            .padding(.trailing, Kit.s8)
            .padding(.vertical, Kit.s8)
            Rectangle().fill(Kit.border).frame(height: Kit.border1)
            ScrollView {
                LazyVStack(spacing: Kit.s2) {
                    ForEach(items) { item in row(item) }
                    if items.isEmpty {
                        Text("Nothing has that name.").kit(.body).foregroundStyle(Kit.muted)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(Kit.s8)
                    }
                }
                .padding(Kit.s8)
            }
        }
        .background(Kit.background)
        .onAppear { focused = true }
    }

    private func choose(_ item: Item) {
        dismiss()
        // A sheet it opens waits for this one to go.
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.35, execute: item.act)
    }

    private func row(_ item: Item) -> some View {
        Button { choose(item) } label: {
            HStack(spacing: Kit.s12) {
                Group {
                    if let row = item.row {
                        LastPictureView(picture: row.picture, kind: row.kind, radius: Kit.radiusThumb, small: true)
                            .frame(width: Kit.thumb.width, height: Kit.thumb.height)
                    } else {
                        Image(systemName: item.symbol).font(.system(size: Tokens.Size.iconPlace, weight: .regular))
                            .foregroundStyle(Kit.muted)
                            .frame(width: Kit.thumb.width)
                    }
                }
                Text(unbroken(item.label)).kit(item.row == nil ? .label : .labelStrong).foregroundStyle(Kit.text).lineLimit(1)
                Spacer(minLength: Kit.s8)
                if let row = item.row {
                    Status(kind: row.lamp, word: row.status, working: row.working)
                } else if !item.note.isEmpty {
                    Text(item.note).kit(.small).foregroundStyle(Kit.muted).lineLimit(1)
                }
            }
            .padding(.horizontal, Kit.s8)
            .frame(maxWidth: .infinity, minHeight: item.row == nil ? Kit.control : Tokens.Sidebar.computerRow, alignment: .leading)
        }
        .buttonStyle(PaletteRowStyle())
        .disabled(!item.enabled)
        .opacity(item.enabled ? 1 : Kit.disabledOpacity)
        .accessibilityLabel(item.row?.spoken ?? item.label)
    }
}

private struct PaletteRowStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(configuration.isPressed ? Kit.rowHover : .clear, in: Kit.continuous(Kit.radiusControl))
            .contentShape(Rectangle())
    }
}
