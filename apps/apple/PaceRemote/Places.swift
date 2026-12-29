import SwiftUI

// The app's places and the way between them (brand/README.md, "Dock",
// "Sidebar", "Rail"): a phone's dock, and a tablet's sidebar with the
// fleet's computers in it, or the rail it folds into.

/// The app's own pages.
enum Place: CaseIterable {
    case home, fleet, settings

    var name: String {
        let words = placeWords()
        switch self {
        case .home: return words.home
        case .fleet: return words.fleet
        case .settings: return words.settings
        }
    }

    var symbol: String {
        switch self {
        case .home: return "house"
        case .fleet: return "square.grid.2x2"
        case .settings: return "slider.horizontal.3"
        }
    }

    /// The symbol's size where the kit's icon is `icon`: the house's ink
    /// fills more of its box than the others'.
    func size(_ icon: CGFloat) -> CGFloat { self == .home ? icon - Kit.s2 : icon }
}

// MARK: Dock

/// A phone's three places, floating over the page.
struct Dock: View {
    @Binding var page: Place

    var body: some View {
        HStack(spacing: 0) {
            ForEach(Place.allCases, id: \.self) { place in item(place) }
        }
        .padding(Tokens.Dock.padding)
        .frame(height: Tokens.Dock.height)
        .frame(maxWidth: Kit.dialog)
        .background(Kit.surface, in: Kit.continuous(Kit.radiusDock))
        .overlay(Kit.continuous(Kit.radiusDock).strokeBorder(Kit.floatBorder, lineWidth: Kit.border1))
        .floatingShadow()
        // As a tab bar: its words stop growing at the largest standard size,
        // and a long press shows the item large.
        .dynamicTypeSize(...DynamicTypeSize.xxLarge)
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(.isTabBar)
    }

    private func item(_ place: Place) -> some View {
        let on = page == place
        return Button {
            guard !on else { return }
            Haptic.selection()
            page = place
        } label: {
            VStack(spacing: Tokens.Dock.iconGap) {
                Image(systemName: place.symbol).font(.system(size: place.size(Kit.iconTouch), weight: .regular))
                    .frame(height: Kit.iconTouch)
                    .accessibilityHidden(true)
                Text(place.name).kit(.dock).lineLimit(1)
            }
            .foregroundStyle(on ? Kit.text : Kit.muted)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(
                on ? Kit.quiet : .clear, in: Kit.continuous(Kit.concentric(Kit.radiusDock, Tokens.Dock.padding)))
            .contentShape(Rectangle())
        }
        .buttonStyle(PressStyle())
        .accessibilityShowsLargeContentViewer {
            Label(place.name, systemImage: place.symbol)
        }
        .accessibilityLabel(place.name)
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

// MARK: Sidebar

/// A tablet's left column on the window's ground: the search field, the
/// places, then the fleet's computers, each with its last picture.
struct Sidebar: View {
    @ObservedObject var workspace: Workspace
    /// Folds it into the rail.
    let fold: () -> Void
    @EnvironmentObject private var model: AppModel

    var body: some View {
        let list = workspace.computers
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Wordmark(height: 17)
                Spacer(minLength: Kit.s8)
                Button(action: fold) { Image(systemName: "sidebar.leading") }
                    .buttonStyle(IconButtonStyle(muted: true))
                    .accessibilityLabel(placeWords().foldSidebar)
            }
            .padding(.leading, Kit.s8)
            .frame(height: Tokens.Size.titleRow)
            .modifier(ClearOfWindowControls())
            search
                .padding(.bottom, Tokens.Sidebar.searchBottom)
            VStack(spacing: Tokens.Sidebar.rowGap) {
                PlaceRow(workspace: workspace, place: .home)
                PlaceRow(workspace: workspace, place: .fleet)
            }
            // The list alone scrolls, between the places and the foot.
            ScrollView {
                VStack(alignment: .leading, spacing: Tokens.Sidebar.rowGap) {
                    heading(list.title, add: true)
                    if !list.sideBySide.isEmpty { SideBySideRow(workspace: workspace, label: list.sideBySide) }
                    ForEach(list.sections, id: \.title) { section in
                        if !section.title.isEmpty { heading(section.title, add: false) }
                        ForEach(section.rows, id: \.name) { row in ComputerRow(workspace: workspace, row: row) }
                    }
                }
            }
            .scrollBounceBehavior(.basedOnSize)
            .modifier(FadesWhereCut())
            VStack(spacing: Tokens.Sidebar.rowGap) {
                if let tailscale = tailscaleRow(off: false, key: model.keyWarning) {
                    Button { model.start(.tailscale) } label: {
                        HStack(spacing: Tokens.Sidebar.iconGap) {
                            Lamp(kind: tailscale.lamp).frame(width: Tokens.Size.iconPlace)
                            Text(tailscale.word).kit(.label)
                            Spacer(minLength: 0)
                        }
                    }
                    .buttonStyle(GroundRowStyle())
                }
                PlaceRow(workspace: workspace, place: .settings)
            }
            .padding(.top, Kit.s8)
        }
        .padding(.horizontal, Tokens.Sidebar.padding)
        .padding(.bottom, Tokens.Sidebar.padding)
        .frame(width: Tokens.Size.sidebar)
        .frame(maxHeight: .infinity)
        .background(Kit.ground.ignoresSafeArea())
        // The column keeps its width, so its words stop growing where a
        // name would no longer read on a line.
        .dynamicTypeSize(...DynamicTypeSize.accessibility1)
        .accessibilityElement(children: .contain)
    }

    private var search: some View {
        Button { workspace.finding = true } label: {
            HStack(spacing: Tokens.Sidebar.rowInset) {
                Image(systemName: "magnifyingglass").font(.system(size: Kit.icon, weight: .regular))
                Text(placeWords().find).kit(.label).lineLimit(1)
                Spacer(minLength: 0)
            }
            .foregroundStyle(Kit.muted)
            .padding(.horizontal, Tokens.Sidebar.rowInset)
            .frame(minHeight: Kit.control)
            .background(Kit.groundQuiet, in: Kit.continuous(Kit.radiusControl))
            .contentShape(Rectangle())
        }
        .buttonStyle(PressStyle())
        // With a computer's screen in front, the keys are the computer's.
        .keyboardShortcut(workspace.shown ? nil : KeyboardShortcut("k"))
    }

    private func heading(_ title: String, add: Bool) -> some View {
        HStack(spacing: 0) {
            Text(title).kit(.caption).foregroundStyle(Kit.faint).accessibilityAddTraits(.isHeader)
            Spacer(minLength: Kit.s8)
            if add, let entry = model.fleetMenu?.add {
                Button { model.startOrExplain(entry) } label: {
                    Image(systemName: "plus").font(.system(size: Kit.icon, weight: .regular)).foregroundStyle(Kit.muted)
                        .frame(width: Kit.control, height: Kit.control)
                        .contentShape(Rectangle())
                }
                .buttonStyle(PressStyle())
                .opacity(entry.enabled ? 1 : Kit.disabledOpacity)
                .accessibilityLabel(entry.label)
                // Its target reaches past the heading's line.
                .padding(.vertical, -Kit.s12)
                .padding(.trailing, -Kit.s12)
            }
        }
        .padding(.horizontal, Tokens.Sidebar.rowInset)
        .padding(.top, Tokens.Sidebar.headingTop)
        .padding(.bottom, Tokens.Sidebar.headingBottom)
    }
}

/// A row on the ground: no fill of its own, lighter under a finger, and the
/// surface with its border while chosen.
private struct GroundRowStyle: ButtonStyle {
    var on = false
    var radius = Kit.radiusControl
    var padding = Tokens.Sidebar.rowInset

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .foregroundStyle(on ? Kit.text : Kit.muted)
            .padding(.horizontal, padding)
            .frame(maxWidth: .infinity, minHeight: Kit.control, alignment: .leading)
            .background(on ? Kit.surface : (configuration.isPressed ? Kit.groundHover : .clear), in: Kit.continuous(radius))
            .overlay { if on { Kit.continuous(radius).strokeBorder(Kit.border, lineWidth: Kit.border1) } }
            .contentShape(Rectangle())
            .kitPress(configuration.isPressed)
    }
}

private struct PlaceRow: View {
    @ObservedObject var workspace: Workspace
    let place: Place

    var body: some View {
        let on = !workspace.shown && workspace.page == place
        Button {
            if !on { Haptic.selection() }
            workspace.go(place)
        } label: {
            HStack(spacing: Tokens.Sidebar.iconGap) {
                Image(systemName: place.symbol).font(.system(size: place.size(Tokens.Size.iconPlace), weight: .regular))
                    .frame(width: Tokens.Size.iconPlace + Kit.s4)
                    .accessibilityHidden(true)
                Text(place.name).kit(.label).lineLimit(1)
                Spacer(minLength: 0)
            }
        }
        .buttonStyle(GroundRowStyle(on: on))
        .accessibilityLabel(place.name)
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

/// Every open screen beside the others, while two or more are open.
private struct SideBySideRow: View {
    @ObservedObject var workspace: Workspace
    let label: String

    var body: some View {
        let on = workspace.shown && workspace.view.grid
        Button { workspace.showSideBySide() } label: {
            HStack(spacing: Tokens.Sidebar.iconGap) {
                Image(systemName: "square.split.2x1").font(.system(size: Tokens.Size.iconPlace, weight: .regular))
                    .frame(width: Tokens.Size.iconPlace + Kit.s4)
                    .accessibilityHidden(true)
                Text(label).kit(.label).lineLimit(1)
                Spacer(minLength: 0)
            }
        }
        .buttonStyle(GroundRowStyle(on: on))
        .accessibilityLabel(label)
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

private struct ComputerRow: View {
    @ObservedObject var workspace: Workspace
    let row: SidebarRow
    @Environment(\.dynamicTypeSize) private var type

    var body: some View {
        let on = row.front && !workspace.view.grid
        Button {
            if !on { Haptic.selection() }
            workspace.perform(row.press, on: row.name)
        } label: {
            HStack(spacing: Tokens.Sidebar.thumbGap) {
                LastPictureView(
                    picture: row.picture, kind: row.kind, radius: Kit.radiusThumb, ground: Kit.groundQuiet, small: true)
                    .frame(width: Kit.thumb.width, height: Kit.thumb.height)
                VStack(alignment: .leading, spacing: 0) {
                    Text(unbroken(row.label)).kit(.labelStrong).foregroundStyle(Kit.text)
                        .lineLimit(type.isAccessibilitySize ? 2 : 1)
                    HStack(spacing: Kit.s4 + Kit.s2) {
                        if row.working { KitSpinner(size: 10) } else { Lamp(kind: row.lamp) }
                        Text(row.status).kit(.caption).foregroundStyle(Kit.muted).lineLimit(1)
                            .contentTransition(.opacity)
                    }
                    .animation(Motion.animation(.state), value: row.status)
                }
                Spacer(minLength: 0)
            }
            .multilineTextAlignment(.leading)
            .frame(minHeight: Tokens.Sidebar.computerRow)
        }
        .buttonStyle(GroundRowStyle(on: on, radius: Kit.radiusRow, padding: Tokens.Sidebar.computerInset))
        .contextMenu { ComputerMenu(name: row.name) }
        .accessibilityLabel(row.spoken)
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

// MARK: Rail

/// The sidebar folded: the computers' pictures alone, with a lamp on each
/// that has something open here. Each says its name beside it under a pointer
/// at rest, and an icon under a finger held on it; a computer's hold opens
/// its menu.
struct Rail: View {
    @ObservedObject var workspace: Workspace
    let unfold: () -> Void
    @EnvironmentObject private var model: AppModel
    @State private var said: RailName?

    fileprivate static let space = "rail"

    var body: some View {
        let list = workspace.computers
        VStack(spacing: 0) {
            Mark(height: Kit.s20)
                .frame(height: Tokens.Size.titleRow)
                .modifier(ClearOfWindowControls())
            icon("magnifyingglass", placeWords().find, on: false) { workspace.finding = true }
                // With a computer's screen in front, the keys are the computer's.
                .keyboardShortcut(workspace.shown ? nil : KeyboardShortcut("k"))
            place(.home)
            place(.fleet)
            ScrollView {
                VStack(spacing: Tokens.Rail.gap) {
                    if !list.sideBySide.isEmpty {
                        icon("square.split.2x1", list.sideBySide, on: workspace.shown && workspace.view.grid) {
                            workspace.showSideBySide()
                        }
                    }
                    ForEach(list.sections.flatMap(\.rows), id: \.name) { row in
                        RailPicture(workspace: workspace, row: row, said: $said)
                    }
                    if let add = model.fleetMenu?.add {
                        icon("plus", add.label, on: false) { model.startOrExplain(add) }
                            .opacity(add.enabled ? 1 : Kit.disabledOpacity)
                    }
                }
                .padding(.vertical, Kit.s8)
                .frame(maxWidth: .infinity)
            }
            .scrollBounceBehavior(.basedOnSize)
            .modifier(FadesWhereCut())
            if let tailscale = tailscaleRow(off: false, key: model.keyWarning) {
                RailButton(name: tailscale.word, said: $said) { model.start(.tailscale) } label: {
                    Lamp(kind: tailscale.lamp).frame(width: Kit.control, height: Kit.control)
                }
            }
            icon("sidebar.leading", placeWords().unfoldSidebar, on: false, press: unfold)
            place(.settings)
        }
        .padding(.bottom, Tokens.Sidebar.padding)
        .frame(width: Tokens.Size.rail)
        .frame(maxHeight: .infinity)
        .background(Kit.ground.ignoresSafeArea())
        .coordinateSpace(.named(Self.space))
        .overlay(alignment: .topLeading) {
            if let said {
                RailNameView(name: said.name)
                    .frame(height: 0)
                    .offset(x: (Tokens.Size.rail + Tokens.Rail.thumb[0]) / 2 + Kit.s8, y: said.middle)
                    .transition(.opacity)
                    .id(said.name)
            }
        }
        .animation(Motion.animation(said == nil ? .leave : .enter), value: said)
        .accessibilityElement(children: .contain)
    }

    private func place(_ place: Place) -> some View {
        icon(place.symbol, place.name, on: !workspace.shown && workspace.page == place) { workspace.go(place) }
    }

    private func icon(_ symbol: String, _ label: String, on: Bool, press: @escaping () -> Void) -> some View {
        RailButton(name: label, said: $said, press: press) {
            Image(systemName: symbol).font(.system(size: Tokens.Rail.icon, weight: .regular))
                .foregroundStyle(on ? Kit.text : Kit.muted)
                .frame(width: Kit.thumb.width - Kit.s4, height: Kit.control)
                .background(on ? Kit.surface : .clear, in: Kit.continuous(Kit.radiusControl))
                .overlay { if on { Kit.continuous(Kit.radiusControl).strokeBorder(Kit.border, lineWidth: Kit.border1) } }
        }
        .accessibilityAddTraits(on ? .isSelected : [])
        .accessibilityShowsLargeContentViewer { Label(label, systemImage: symbol) }
    }
}

/// The name the rail says now, and how far down.
private struct RailName: Equatable {
    var name: String
    var middle: CGFloat
}

/// A name beside what is drawn as an icon or a picture alone (brand/README.md,
/// "Icon Button and Tooltip"): the one inverted thing in the app. A screen
/// reader has it from the button itself.
private struct RailNameView: View {
    let name: String

    var body: some View {
        AtMost(width: 240) {
            Text(name).kit(.small).foregroundStyle(Kit.background)
        }
        .padding(.horizontal, Kit.s8)
        .padding(.vertical, Kit.s4)
        .background(Kit.text, in: Kit.continuous(Kit.radiusControl))
        .fixedSize()
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

/// One of the rail's: a press acts; a pointer at rest on it, and a finger held
/// on it, say its name. A hold is no press, so lifting the finger then does
/// nothing.
private struct RailButton<Content: View>: View {
    let name: String
    @Binding var said: RailName?
    /// A finger held on it says its name; a computer's opens its menu instead.
    var holds = true
    let press: () -> Void
    @ViewBuilder let label: Content
    @State private var middle: CGFloat = 0
    @State private var held = false
    @State private var waiting: Task<Void, Never>?

    var body: some View {
        Button {
            guard !held else {
                held = false
                return
            }
            hush()
            press()
        } label: {
            label.contentShape(Rectangle())
        }
        .buttonStyle(ToldPressStyle(pressed: pressed))
        .onGeometryChange(for: CGFloat.self) { $0.frame(in: .named(Rail.space)).midY } action: { middle = $0 }
        .onHover { over in
            guard over else { return hush() }
            wait(Tokens.Feedback.tooltipDelay) { say() }
        }
        .onDisappear { hush() }
        .accessibilityLabel(name)
    }

    private func pressed(_ down: Bool) {
        if down {
            held = false
            hush()
            guard holds else { return }
            wait(Tokens.Feedback.tooltipDelay) {
                held = true
                Haptic.selection()
                say()
                wait(Tokens.Feedback.tooltipHeld) { hush() }
            }
        } else if held {
            // Lifted off it, no press follows to take the hold back.
            Task { held = false }
        } else if said?.name != name {
            // Let go before it was a hold; a name being said keeps its time.
            waiting?.cancel()
        }
    }

    private func say() { said = RailName(name: name, middle: middle) }

    private func hush() {
        waiting?.cancel()
        if said?.name == name { said = nil }
    }

    private func wait(_ ms: Double, then act: @escaping @MainActor () -> Void) {
        waiting?.cancel()
        waiting = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(ms))
            if !Task.isCancelled { act() }
        }
    }
}

/// A plain press that says when it begins and ends.
private struct ToldPressStyle: ButtonStyle {
    let pressed: (Bool) -> Void

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .kitPress(configuration.isPressed)
            .onChange(of: configuration.isPressed) { _, down in pressed(down) }
    }
}

private struct RailPicture: View {
    @ObservedObject var workspace: Workspace
    let row: SidebarRow
    @Binding var said: RailName?

    var body: some View {
        let on = row.front && !workspace.view.grid
        let (width, height) = (Tokens.Rail.thumb[0], Tokens.Rail.thumb[1])
        let ring = Kit.focusRing
        RailButton(name: row.spoken, said: $said, holds: false) {
            if !on { Haptic.selection() }
            workspace.perform(row.press, on: row.name)
        } label: {
            LastPictureView(
                picture: row.picture, kind: row.kind, radius: Kit.radiusControl, ground: Kit.groundQuiet, small: true)
                .frame(width: width, height: height)
                .overlay(alignment: .bottomTrailing) {
                    if row.open {
                        Circle().fill(row.lamp.color)
                            .padding(Tokens.Rail.lampRing)
                            .background(Kit.ground, in: Circle())
                            .frame(
                                width: Tokens.Rail.lamp + 2 * Tokens.Rail.lampRing,
                                height: Tokens.Rail.lamp + 2 * Tokens.Rail.lampRing)
                            .offset(x: Tokens.Rail.lampOut + Tokens.Rail.lampRing, y: Tokens.Rail.lampOut + Tokens.Rail.lampRing)
                    }
                }
                .overlay {
                    if on {
                        Kit.continuous(Kit.radiusControl + 2 * ring).strokeBorder(Kit.text, lineWidth: ring)
                            .padding(-2 * ring)
                    }
                }
                // A finger's height around the picture.
                .frame(minHeight: Kit.control)
        }
        .contextMenu { ComputerMenu(name: row.name, named: true) }
        .accessibilityAddTraits(on ? .isSelected : [])
        .accessibilityShowsLargeContentViewer { Text(row.spoken) }
    }
}

/// Keeps the sidebar's first row clear of an iPad window's own buttons,
/// which iPadOS 26 and later draw in a window's top left corner.
private struct ClearOfWindowControls: ViewModifier {
    func body(content: Content) -> some View {
        if #available(iOS 26.0, *) {
            content.containerCornerOffset(.leading, sizeToFit: true)
        } else {
            content
        }
    }
}

// MARK: The Tablet's Window

/// The window of a tablet with room (`workspace_room`): the sidebar or the
/// rail on its ground, and beside it the page, or what is open.
struct TabletWindow<Page: View>: View {
    @ObservedObject var workspace: Workspace
    @ObservedObject var model: AppModel
    /// The window's width.
    let width: CGFloat
    @ViewBuilder let page: Page
    /// The person folded it; found folded next time.
    @AppStorage("sidebar.folded") private var folded = false
    /// In a window too narrow to keep the sidebar beside the page, it opens
    /// over it until something is chosen.
    @State private var over = false

    /// The sidebar beside the page leaves it a page's worth of room.
    private var roomy: Bool { width - Tokens.Size.sidebar >= Tokens.Lead.stackBelow }

    var body: some View {
        let open = workspace.shown && !workspace.view.items.isEmpty
        let bare = open && workspace.view.fullScreen
        HStack(spacing: 0) {
            if !bare {
                if roomy, !folded {
                    Sidebar(workspace: workspace) { folded = true }
                } else {
                    Rail(workspace: workspace) { if roomy { folded = false } else { over = true } }
                        // A name it says reaches over the page.
                        .zIndex(1)
                }
            }
            ZStack {
                if open {
                    WorkspaceView(workspace: workspace, app: model, beside: true)
                } else {
                    page.modifier(SheetCorner(on: true))
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(Kit.ground.ignoresSafeArea())
        .overlay(alignment: .leading) {
            if over {
                ZStack(alignment: .leading) {
                    Kit.backdrop.ignoresSafeArea()
                        .onTapGesture { over = false }
                        .accessibilityLabel(placeWords().foldSidebar)
                        .accessibilityAddTraits(.isButton)
                        .accessibilityAction { over = false }
                    Sidebar(workspace: workspace) { over = false }
                        .transition(Motion.arrive(from: .leading))
                }
                .transition(.opacity.animation(Motion.animation(.enter)))
            }
        }
        .animation(Motion.animation(.enter), value: over)
        .onChange(of: workspace.shown) { _, _ in over = false }
        .onChange(of: workspace.page) { _, _ in over = false }
        .onChange(of: workspace.view.front) { _, _ in over = false }
        .onChange(of: roomy) { _, _ in over = false }
        .onChange(of: workspace.finding) { _, finding in if finding { over = false } }
    }
}
