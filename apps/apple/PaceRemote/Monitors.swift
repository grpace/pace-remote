import SwiftUI

/// What the picture shows for each computer, remembered on this device as
/// the desktop viewer remembers it (`monitors.json`): a monitor's id, or
/// every monitor as one picture. The next session opens on the same.
enum MonitorChoice {
    private static func key(_ address: String) -> String { "monitor.\(address)" }

    /// The last choice for this computer: nil for none, `.some(nil)` for
    /// All Monitors, else the monitor's id.
    static func remembered(for address: String) -> String?? {
        guard let value = UserDefaults.standard.string(forKey: key(address)) else { return nil }
        return .some(value == "all" ? nil : value)
    }

    static func remember(_ id: String?, for address: String) {
        UserDefaults.standard.set(id ?? "all", forKey: key(address))
    }

    /// Forgets the monitor chosen for this computer: it was asked for a
    /// screen this device's size instead, which the shared core remembers
    /// and asks for again.
    static func forget(for address: String) {
        UserDefaults.standard.removeObject(forKey: key(address))
    }
}

extension MonitorList {
    /// Each monitor's place in the all-monitors picture, as fractions of
    /// it (0 to 1), in the list's order. An added screen is in that picture
    /// too, so the shared core works them out.
    var places: [CGRect] {
        menu.places.map {
            CGRect(x: CGFloat($0.x), y: CGFloat($0.y), width: CGFloat($0.width), height: CGFloat($0.height))
        }
    }

    /// What the picture shows, in a notice: "DP-1, 1920 × 1080", or
    /// "All Monitors, 4800 × 1224 at 53%".
    var shownWords: String {
        if fittedShown { return "an added screen" }
        if allShown { return "All Monitors, \(menu.allSize)" }
        guard let m = monitors.first(where: \.shown) else { return "" }
        return "\(m.shownName), \(m.width) × \(m.height)"
    }

    /// Whether the person can choose: more than one monitor, and the
    /// choice is not the host's own (a Wayland desktop's dialog).
    var choosable: Bool { monitors.count > 1 && !chosenOnHost }

    /// Whether the computer says anything of a screen this device's size:
    /// that it makes one, or why it cannot.
    var saysFitted: Bool { canFit || fittedShown || !cannotFit.isEmpty }

    /// Whether it says anything of the privacy screen.
    var saysPrivacy: Bool { canBlank || privacyOn || !cannotBlank.isEmpty }

    /// Whether the Monitors menu has anything in it: a choice of monitors,
    /// a screen this size, the privacy screen, or One Screen.
    var hasMenu: Bool { monitors.count > 1 || saysFitted || saysPrivacy || saysOneScreen }

    /// The monitor under a point of the all-monitors picture (fractions):
    /// the one there, or the nearest across a gap.
    func monitor(at f: CGPoint) -> MonitorInfo? {
        let places = self.places
        guard !places.isEmpty else { return nil }
        func distance(_ r: CGRect) -> CGFloat {
            let dx = max(r.minX - f.x, 0, f.x - r.maxX)
            let dy = max(r.minY - f.y, 0, f.y - r.maxY)
            return hypot(dx, dy)
        }
        let i = places.indices.min(by: { distance(places[$0]) < distance(places[$1]) })!
        return monitors[i]
    }
}

extension MonitorInfo {
    var rect: CGRect { CGRect(x: CGFloat(x), y: CGFloat(y), width: CGFloat(width), height: CGFloat(height)) }
    var shownName: String { name.isEmpty ? "Monitor" : name }
}

/// The Monitors menu (brand/README.md, "Menu" and "Session Bar"): the map
/// of the computer's screens at their places, its own monitors with their
/// sizes, the two ways to add a screen, then Next Monitor and Privacy
/// Screen. A tile and its row choose the same; the one row the picture
/// shows is checked. A row the computer cannot do is muted, with its
/// reason under it. Every word comes from the shared core (`list.menu`).
struct MonitorsMenu: View {
    let list: MonitorList
    let hostName: String
    /// A monitor's id, or nil for All Monitors.
    let choose: (String?) -> Void
    /// Adds a screen at this device's size, joined this way.
    let add: (JoinWay) -> Void
    /// The privacy screen, on or off.
    let privacy: (Bool) -> Void
    /// One Screen on or off, and sized to this device.
    let oneScreen: (Bool, Bool) -> Void
    @Environment(\.accent) private var accent
    @Environment(\.dynamicTypeSize) private var typeSize
    private var menu: ScreenMenu { list.menu }

    /// The computer's own monitors were chosen there, in its dialog; a
    /// screen made for this device can still be left for them.
    private var fixed: Bool { list.chosenOnHost && !list.fittedShown }

    /// As wide as the Session Bar's panel it opens in, which scrolls it
    /// where it is taller than the room.
    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if fixed {
                Text("Chosen in \(hostName)'s screen-sharing dialog.")
                    .kit(.small).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, Kit.s12)
                    .padding(.vertical, Kit.s8)
            }
            if menu.tiles.count > 1 {
                // 16 from the popover's edges, clear of its rounded corners.
                MonitorMap(menu: menu, width: nil, choose: choose)
                    .padding(.top, Kit.s12)
                    .padding(.bottom, Kit.s8)
                    .disabled(fixed)
                divider
            }
            heading(menu.ownHeading)
            groupHint(menu.ownHint)
            // All Monitors first: the computer exactly as it is set up.
            if list.canShowAll {
                row("All Monitors", value: menu.allSize, chosen: list.allShown) { choose(nil) }
                    .disabled(fixed)
            }
            ForEach(list.monitors, id: \.id) { m in
                row(m.shownName, value: "\(m.width) × \(m.height)", chosen: m.shown && !list.allShown) {
                    choose(m.id)
                }
                .disabled(fixed)
            }
            if !menu.addRows.isEmpty {
                divider
                heading(menu.addHeading)
                groupHint(menu.addHint)
                ForEach(menu.addRows, id: \.label) { way in
                    row(way.label, value: "", chosen: way.chosen, muted: !way.can) { add(way.way) }
                        .disabled(!way.acts)
                    reason(way.whyNot.isEmpty ? way.hint : way.whyNot)
                }
            }
            if list.saysPrivacy {
                divider
                row(
                    menu.privacy, value: "", chosen: list.privacyOn,
                    muted: !list.canBlank && !list.privacyOn
                ) {
                    privacy(!list.privacyOn)
                }
                .disabled(!list.canBlank && !list.privacyOn)
                reason(list.privacyOn || list.cannotBlank.isEmpty ? menu.privacyHint : list.cannotBlank)
            }
            if list.saysOneScreen {
                divider
                row(
                    menu.oneScreen, value: "", chosen: list.oneScreenOn,
                    muted: !list.canOneScreen && !list.oneScreenOn
                ) {
                    oneScreen(!list.oneScreenOn, list.oneScreenSized)
                }
                .disabled(!list.canOneScreen && !list.oneScreenOn)
                reason(
                    list.oneScreenOn || list.cannotOneScreen.isEmpty
                        ? menu.oneScreenHint : list.cannotOneScreen)
                row(
                    menu.oneScreenSized, value: "", chosen: list.oneScreenOn && list.oneScreenSized,
                    muted: !list.oneScreenOn
                ) {
                    oneScreen(true, !list.oneScreenSized)
                }
                .disabled(!list.oneScreenOn)
                reason(
                    list.oneScreenOn && !list.oneScreenNote.isEmpty
                        ? list.oneScreenNote : menu.oneScreenSizedHint)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }

    /// What a group's rows do, under its heading, in line with it.
    @ViewBuilder private func groupHint(_ text: String) -> some View {
        if !text.isEmpty {
            Text(text)
                .kit(.small).foregroundStyle(Kit.muted)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, Kit.s8)
                .padding(.bottom, Kit.s4)
        }
    }

    /// A group's heading: what its choices do to the computer.
    private func heading(_ text: String) -> some View {
        Text(text)
            .kit(.label).foregroundStyle(Kit.text)
            .padding(.horizontal, Kit.s8)
            .padding(.top, Kit.s8)
            .padding(.bottom, Kit.s4)
            .accessibilityAddTraits(.isHeader)
    }

    /// What the row above does, or why the computer cannot.
    @ViewBuilder private func reason(_ why: String) -> some View {
        if !why.isEmpty {
            Text(why)
                .kit(.small).foregroundStyle(Kit.muted)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.leading, Kit.s8 + 20 + Kit.s8)
                .padding(.trailing, Kit.s8)
                .padding(.bottom, Kit.s8)
        }
    }

    private var divider: some View {
        Rectangle().fill(Kit.border).frame(height: Kit.border1).padding(.vertical, Kit.s4)
    }

    private func row(
        _ name: String, value: String, chosen: Bool, muted: Bool = false, action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(alignment: .firstTextBaseline, spacing: Kit.s8) {
                Image(systemName: "checkmark").font(.system(size: 15, weight: .medium)).frame(width: 20)
                    .opacity(chosen ? 1 : 0)
                // The name whole, never cut: its size beside it where both
                // fit on one line, else under it, and a long name wraps.
                if typeSize.isAccessibilitySize || value.isEmpty {
                    stacked(name, value)
                } else {
                    ViewThatFits(in: .horizontal) {
                        HStack(alignment: .firstTextBaseline, spacing: Kit.s16) {
                            Text(name).kit(.label).lineLimit(1)
                            Spacer(minLength: 0)
                            Text(verbatim: value).kit(.code).foregroundStyle(Kit.muted).lineLimit(1)
                        }
                        stacked(name, value)
                    }
                }
            }
            .foregroundStyle(chosen ? accent.text : (muted ? Kit.muted : Kit.text))
            .padding(.horizontal, Kit.s8)
            .frame(minHeight: Kit.control)
            .contentShape(Rectangle())
        }
        .buttonStyle(MenuRowStyle())
        .accessibilityLabel(value.isEmpty ? name : "\(name), \(value)")
        .accessibilityAddTraits(chosen ? .isSelected : [])
    }
}

extension MonitorsMenu {
    /// A row's name, wrapping, with its size under it.
    fileprivate func stacked(_ name: String, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: Kit.s2) {
            Text(name).kit(.label).fixedSize(horizontal: false, vertical: true)
            if !value.isEmpty {
                Text(verbatim: value).kit(.code).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.vertical, Kit.s4)
    }
}

/// A menu row: the row-hover color under the finger.
struct MenuRowStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(
                configuration.isPressed ? Kit.rowHover : .clear,
                in: Kit.continuous(Kit.radiusControl))
            .animation(Motion.press(configuration.isPressed), value: configuration.isPressed)
    }
}

/// The computer's screens at their places, to scale, within the menu's
/// width less 24 (16 from the popover's edges with its padding) and at most
/// 88 tall, centered: its monitors, and an added screen where it really
/// is. Tiles carry no words; the rows name them.
private struct MonitorMap: View {
    let menu: ScreenMenu
    /// The menu's width, or nil in a sheet, where the map takes the
    /// sheet's.
    let width: CGFloat?
    let choose: (String?) -> Void
    static let maxHeight: CGFloat = 88

    var body: some View {
        let w = CGFloat(menu.mapWidth)
        let h = CGFloat(menu.mapHeight)
        GeometryReader { geo in
            let width = geo.size.width - Kit.s24
            let scale = w > 0 && h > 0 ? min(width / w, Self.maxHeight / h) : 0
            let size = CGSize(width: w * scale, height: h * scale)
            let origin = CGPoint(x: (geo.size.width - size.width) / 2, y: 0)
            ZStack(alignment: .topLeading) {
                ForEach(Array(menu.tiles.enumerated()), id: \.offset) { _, tile in
                    Button {
                        if let id = tile.monitor { choose(id) }
                    } label: {
                        // Its number, as its row names it ("Monitor 2"), so
                        // no tile is an empty box.
                        Text(tile.label).kit(.label)
                    }
                    .buttonStyle(TileStyle(chosen: tile.chosen, added: tile.monitor == nil))
                    .disabled(tile.monitor == nil)
                    .frame(width: CGFloat(tile.width) * size.width - 2, height: CGFloat(tile.height) * size.height - 2)
                    .offset(x: origin.x + CGFloat(tile.x) * size.width + 1, y: CGFloat(tile.y) * size.height + 1)
                    .accessibilityLabel(tile.label.isEmpty ? "Added Screen" : "Monitor \(tile.label)")
                }
            }
            .frame(width: geo.size.width, height: size.height, alignment: .topLeading)
        }
        .frame(height: mapHeight)
    }

    /// The map's height at the menu's width; in a sheet, wide enough for
    /// the most it may be.
    private var mapHeight: CGFloat {
        guard menu.mapWidth > 0, menu.mapHeight > 0 else { return 0 }
        guard let width else { return Self.maxHeight }
        return min(Self.maxHeight, CGFloat(menu.mapHeight) * (width - Kit.s8 - Kit.s24) / CGFloat(menu.mapWidth))
    }
}

/// A tile: the key cap's corner, the row-hover fill and the strong border;
/// chosen, the accent's soft tint and the accent; under the finger, a
/// 2 border in the accent's text color.
private struct TileStyle: ButtonStyle {
    let chosen: Bool
    /// An added screen: a dashed border, as it is no monitor of the
    /// computer's (brand/README.md, "Menu").
    var added = false
    @Environment(\.accent) private var accent

    func makeBody(configuration: Configuration) -> some View {
        let edge = configuration.isPressed ? accent.text : (chosen ? accent.accent : Kit.borderStrong)
        let width = configuration.isPressed ? 2 : Kit.border1
        Kit.continuous(Kit.radiusKey)
            .fill(chosen ? accent.soft : Kit.rowHover)
            .overlay(
                Kit.continuous(Kit.radiusKey)
                    .strokeBorder(edge, style: StrokeStyle(lineWidth: width, dash: added ? [4, 3] : []))
            )
            .overlay(configuration.label.foregroundStyle(chosen ? accent.text : Kit.muted))
            .contentShape(Rectangle())
    }
}
