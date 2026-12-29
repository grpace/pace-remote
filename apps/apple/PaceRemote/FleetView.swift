import SwiftUI

// The Fleet page (brand/README.md, "Table"): every device of the fleet,
// whatever it is, in one place, where devices are added and their access
// changed. The rows, the filters and every word are the core's
// (`fleet_table`, `Device::fleet_panels`).

struct FleetView: View {
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var workspace: Workspace
    @ObservedObject private var adminUnlock = AdminUnlockChoice.shared
    /// Beside a tablet's sidebar.
    var beside = false
    @Environment(\.dockInset) private var dockInset
    @Environment(\.dynamicTypeSize) private var type
    @State private var filter = FleetFilter.all
    @State private var search = ""

    var body: some View {
        let table = fleetTable(
            devices: model.devices, now: workspace.now, groups: model.groups.map(\.name),
            view: FleetChoice(filter: filter, search: search, tries: true))
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: Kit.s16) {
                    head(table.title)
                    PageBanners(home: false)
                    // One row where there is room for both, as on a desktop.
                    if beside, !type.isAccessibilitySize, table.search, !table.chips.isEmpty {
                        HStack(spacing: Kit.s16) {
                            chips(table, runsOut: false)
                            find.frame(width: Tokens.Size.find)
                        }
                    } else {
                        if table.search { find }
                        if !table.chips.isEmpty { chips(table) }
                    }
                    FleetTableView(table: table)
                    if let panels = model.panels { FleetPanelsView(panels: panels) }
                }
                .kitPage(max: Kit.pageWide)
            }
            .revealsFields(proxy)
        }
        .contentMargins(.bottom, dockInset, for: .scrollContent)
        .contentMargins(.bottom, dockInset, for: .scrollIndicators)
        .scrollDismissesKeyboard(.interactively)
        .background(Kit.background.ignoresSafeArea())
        .refreshable { await model.checkHosts() }
        .statusBarScrim()
    }

    private var find: some View {
        Field(label: "", text: $search, prompt: placeWords().searchDevices, symbol: "magnifyingglass")
            .accessibilityLabel(placeWords().searchDevices)
    }

    private func head(_ title: String) -> some View {
        PageHeader(title) {
            if beside {
                HStack(spacing: Kit.s8) {
                    lockChip
                    AddButton()
                    fleetMenu
                }
            } else {
                HStack(spacing: 0) {
                    lockChip.padding(.trailing, Kit.s4)
                    AddButton(icon: true).padding(.trailing, (Kit.control - Kit.s24) / 2)
                    fleetMenu.padding(.trailing, -(Kit.control - Kit.s24) / 2)
                }
            }
        }
    }

    /// Whether routine fleet changes are unlocked here: a neutral open lock
    /// while they are (Lock locks), and Locked once they aren't (a tap asks
    /// for Face ID and unlocks them), on an admin device whose Admin Unlock
    /// keeps them open at all.
    @ViewBuilder private var lockChip: some View {
        if let chip = adminLockChip(
            admin: model.manages, staysUnlocked: adminUnlock.window != .askEveryTime,
            unlocked: model.adminUnlocked, minutesLeft: model.adminUnlockMinutes.map { UInt32($0) },
            canUnlockNow: true)
        {
            LockChipView(chip: chip) { chip.locked ? model.unlockAdmin() : model.lockAdmin() }
        }
    }

    /// The fleet's own menu: what has no row or panel of its own.
    private var fleetMenu: some View {
        Menu {
            // An invite to someone else's computer.
            FlowMenuRow(entry: model.fleetMenu?.guest, icon: "person.crop.circle.badge.plus")
            Button(role: .destructive) {
                model.leaving = true
            } label: {
                Label("Leave the Fleet…", systemImage: "rectangle.portrait.and.arrow.right")
            }
        } label: {
            HeadGlyph(symbol: "ellipsis")
        }
        .accessibilityLabel("More for Your Fleet")
        .disabled(model.device == nil)
    }

    private func chips(_ table: FleetTable, runsOut: Bool = true) -> some View {
        // Each filter by what it calls itself; a group's name is its label.
        Chips(
            chips: table.chips.map { Chip(id: $0.label, label: $0.label, chosen: $0.chosen) },
            menu: { label in
                guard case let .group(name) = table.chips.first(where: { $0.label == label })?.filter else { return nil }
                return model.groupMenus[name]
            }, runsOut: runsOut
        ) { label in
            filter = table.chips.first { $0.label == label }?.filter ?? .all
        }
    }
}

/// The table: in columns under their heads where there is room, else a row
/// each with its lines, in one card.
struct FleetTableView: View {
    let table: FleetTable
    @Environment(\.dynamicTypeSize) private var type
    @State private var width: CGFloat = 0

    /// Room for four columns: a tablet's, and never at the accessibility
    /// text sizes.
    private var columns: Bool { width >= Tokens.Size.dialogWide - Kit.s40 && !type.isAccessibilitySize }

    var body: some View {
        VStack(spacing: 0) {
            if columns {
                ShareRow {
                    ForEach(table.columns, id: \.self) { head in
                        Text(head).kit(.status).foregroundStyle(Kit.faint)
                    }
                    Color.clear.frame(height: 1)
                }
                .frame(minHeight: Tokens.Table.head)
                .padding(.horizontal, Tokens.Table.inset)
                .accessibilityHidden(true)
            }
            if !table.noneFound.isEmpty {
                Text(table.noneFound).kit(.body).foregroundStyle(Kit.muted)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(Tokens.Table.inset)
            }
            ForEach(Array(table.rows.enumerated()), id: \.element.name) { index, row in
                if index > 0 || columns {
                    Rectangle().fill(Kit.border).frame(height: Kit.border1)
                        .padding(.horizontal, columns ? 0 : Kit.s8)
                }
                FleetRowView(row: row, columns: columns).transition(Motion.row)
            }
        }
        .padding(Tokens.Table.padding)
        .background(Kit.surface, in: Kit.continuous(Kit.radiusCard))
        .overlay(Kit.continuous(Kit.radiusCard).strokeBorder(Kit.border, lineWidth: Kit.border1))
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
        .animation(Motion.animation(.move), value: table.rows.map(\.name))
    }
}

/// A device's row. A press on a computer's does what its card does; on any
/// other device's it opens the row's menu.
private struct FleetRowView: View {
    let row: FleetRow
    let columns: Bool
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var workspace: Workspace
    @Environment(\.dynamicTypeSize) private var type

    private var hasMenu: Bool { row.press != .nothing || model.menus[row.name] != nil }

    var body: some View {
        Group {
            if row.press != .nothing {
                Button { workspace.perform(row.press, on: row.name) } label: { content }
                    .buttonStyle(RowPressStyle())
                    .contextMenu { menu }
            } else if hasMenu {
                Menu { menu } label: { content }.buttonStyle(RowPressStyle())
            } else {
                content
            }
        }
        .accessibilityLabel(row.spoken)
        .overlay(alignment: .trailing) {
            if hasMenu {
                Menu { menu } label: { Image(systemName: "ellipsis") }
                    .buttonStyle(IconButtonStyle(muted: true))
                    .accessibilityLabel("\(placeWords().more): \(row.label)")
                    .padding(.trailing, columns ? Tokens.Table.inset - Kit.s8 : 0)
            }
        }
    }

    @ViewBuilder private var menu: some View {
        if row.computer, !row.thisDevice { ComputerMenu(name: row.name) } else { DeviceMenu(name: row.name) }
    }

    @ViewBuilder private var content: some View {
        if columns { inColumns } else { inLines }
    }

    private var picture: some View {
        LastPictureView(
            picture: row.picture, kind: row.kind, radius: Kit.radiusThumb, ground: Kit.quiet, small: true)
            .frame(width: Kit.thumb.width, height: Kit.thumb.height)
    }

    @ViewBuilder private var status: some View {
        if !row.status.isEmpty { Status(kind: row.lamp, word: row.status, working: row.working, wraps: true) }
    }

    private var inColumns: some View {
        ShareRow {
            HStack(spacing: Tokens.Table.inset) {
                picture
                CardName(label: row.label).kit(.labelStrong).foregroundStyle(Kit.text)
            }
            Text(row.device).kit(.label).foregroundStyle(Kit.muted).lineLimit(2)
            Text(row.roleLabel).kit(.label).foregroundStyle(Kit.muted).lineLimit(1)
            // A cell of its own even while it says nothing, so the columns
            // line up down the table.
            ZStack(alignment: .leading) { status }.frame(maxWidth: .infinity, alignment: .leading)
            Color.clear.frame(height: 1)
        }
        .multilineTextAlignment(.leading)
        .padding(.horizontal, Tokens.Table.inset)
        .padding(.vertical, Kit.s8)
        .frame(minHeight: Tokens.Table.row)
    }

    /// A word this long at the row's right would take the name's room: it
    /// goes under it.
    private static let longStatus = 13

    private var inLines: some View {
        let stacked = type.isAccessibilitySize || row.status.count > Self.longStatus
        return HStack(alignment: type.isAccessibilitySize ? .top : .center, spacing: Kit.s12) {
            picture
            VStack(alignment: .leading, spacing: Kit.s2) {
                CardName(label: row.label, lines: stacked ? 3 : 2).kit(.labelStrong).foregroundStyle(Kit.text)
                RoleLine(role: row.role, line: row.device, stacked: stacked)
                if stacked { status.padding(.top, Kit.s2) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .layoutPriority(1)
            if !stacked, !row.status.isEmpty {
                Status(kind: row.lamp, word: row.status, working: row.working)
            }
        }
        .multilineTextAlignment(.leading)
        .padding(.leading, Kit.s8)
        .padding(.trailing, hasMenu ? Kit.control : Kit.s8)
        .padding(.vertical, Kit.s8)
        .frame(minHeight: Tokens.Table.row)
        .contentShape(Rectangle())
    }
}

/// The line under a device's name on a phone: its role's badge, where it has
/// one, then what it is, which gives way whole where the row would cut it.
private struct RoleLine: View {
    let role: FleetRole
    let line: String
    let stacked: Bool

    var body: some View {
        if roleWords(role: role).badge {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: Kit.s8) {
                    RoleBadge(role: role)
                    Text(line).kit(.small).foregroundStyle(Kit.muted).lineLimit(1)
                }
                RoleBadge(role: role)
            }
        } else {
            Text(line).kit(.small).foregroundStyle(Kit.muted)
                .lineLimit(stacked ? 3 : 1)
        }
    }
}

/// A row under a finger: the hover surface, inside its card's corner.
private struct RowPressStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(
                configuration.isPressed ? Kit.surfaceHover : .clear,
                in: Kit.continuous(Kit.concentric(Kit.radiusCard, Tokens.Table.padding)))
            .contentShape(Rectangle())
            .animation(Motion.press(configuration.isPressed), value: configuration.isPressed)
    }
}

/// A row of the table: its cells at the kit's shares of the width
/// (`table.columns`), then the menu's column.
private struct ShareRow: Layout {
    private static let gap = Kit.s12

    private func widths(_ width: CGFloat, _ count: Int) -> [CGFloat] {
        let shares = Tokens.Table.columns
        let room = max(0, width - Tokens.Table.menu - Self.gap * CGFloat(count - 1))
        let sum = shares.reduce(0, +)
        return (0..<count).map { $0 < shares.count ? room * shares[$0] / sum : Tokens.Table.menu }
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? Tokens.Size.dialogWide
        let widths = widths(width, subviews.count)
        let height = zip(subviews, widths).map { $0.sizeThatFits(ProposedViewSize(width: $1, height: nil)).height }.max()
        return CGSize(width: width, height: height ?? 0)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var x = bounds.minX
        for (cell, width) in zip(subviews, widths(bounds.width, subviews.count)) {
            cell.place(
                at: CGPoint(x: x, y: bounds.midY), anchor: .leading, proposal: ProposedViewSize(width: width, height: nil))
            x += width + Self.gap
        }
    }
}

/// Under the table: Recovery Code and Groups, side by side where there is
/// room. A press starts the one thing there is to do, or opens a menu of
/// several.
struct FleetPanelsView: View {
    let panels: FleetPanels
    @Environment(\.horizontalSizeClass) private var width
    @Environment(\.dynamicTypeSize) private var type

    var body: some View {
        let layout = width == .regular && !type.isAccessibilitySize
            ? AnyLayout(HStackLayout(alignment: .top, spacing: Tokens.Layout.CardGrid.touch))
            : AnyLayout(VStackLayout(spacing: Tokens.Layout.CardGrid.touch))
        layout {
            FleetPanelView(panel: panels.recovery, icon: "key")
            FleetPanelView(panel: panels.groups, icon: "square.grid.2x2")
        }
        .fixedSize(horizontal: false, vertical: true)
    }
}

private struct FleetPanelView: View {
    let panel: FleetPanel
    let icon: String
    @EnvironmentObject private var model: AppModel

    var body: some View {
        let style = CardButtonStyle(
            padding: EdgeInsets(top: Kit.s16, leading: Kit.s16, bottom: Kit.s16, trailing: Kit.s16))
        Group {
            if panel.entries.count == 1, let entry = panel.entries.first {
                Button {
                    if entry.enabled {
                        model.start(entry.flow)
                    } else {
                        model.explain = AppModel.Explanation(title: panel.title, text: entry.why)
                    }
                } label: {
                    content(chevron: "chevron.right")
                }
                .buttonStyle(style)
            } else if !panel.entries.isEmpty {
                Menu {
                    ForEach(panel.entries, id: \.label) { entry in
                        FlowMenuRow(entry: entry, icon: entry.danger ? "trash" : "pencil")
                    }
                } label: {
                    content(chevron: "chevron.down")
                }
                .buttonStyle(style)
            } else {
                content(chevron: nil)
                    .padding(Kit.s16)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(Kit.surface, in: Kit.continuous(Kit.radiusCard))
                    .overlay(Kit.continuous(Kit.radiusCard).strokeBorder(Kit.border, lineWidth: Kit.border1))
            }
        }
        .accessibilityElement(children: .combine)
    }

    private func content(chevron: String?) -> some View {
        HStack(spacing: Kit.s12) {
            Image(systemName: icon).font(.system(size: Kit.iconTouch, weight: .regular)).foregroundStyle(Kit.text)
                .frame(width: Kit.s24)
            VStack(alignment: .leading, spacing: Kit.s2) {
                Text(panel.title).kit(.labelStrong).foregroundStyle(Kit.text)
                Text(panel.line).kit(.small).foregroundStyle(Kit.muted)
            }
            .multilineTextAlignment(.leading)
            .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: Kit.s8)
            if let chevron {
                Image(systemName: chevron).font(.system(size: 13, weight: .medium)).foregroundStyle(Kit.muted)
            }
        }
        .frame(maxHeight: .infinity)
    }
}
