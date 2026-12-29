import SwiftUI

// Home (brand/README.md, "Lead Card", "Picture Card", "Chips"): the
// computers this device opens, and nothing else. Which one leads, the
// order, every word and what a press does are the core's (`home_page`);
// this draws them.

struct HomeView: View {
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var workspace: Workspace
    /// Beside a tablet's sidebar, which has the search.
    var beside = false
    @Environment(\.dockInset) private var dockInset
    @Environment(\.dynamicTypeSize) private var type
    @State private var search = ""
    @State private var searching = false
    /// The room the cards have.
    @State private var width: CGFloat = 0

    private var page: HomePage {
        homePage(
            devices: model.devices, now: workspace.now, groups: model.groups.map(\.name),
            view: HomeChoice(group: model.homeGroup, search: searching ? search : "", manages: model.manages, tries: true))
    }

    var body: some View {
        let page = page
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: Kit.s16) {
                    head(page)
                    PageBanners(home: true)
                    if !beside {
                        ForEach(workspace.visits, id: \.name) { visit in
                            OpenBehind(says: "\(visit.label) is open, as a guest") { workspace.showComputer(visit.name) }
                        }
                    }
                    if let offline = page.offline {
                        FlowBanner(
                            tone: .warning, title: offline.title, text: offline.text,
                            action: model.reconnecting ? offline.busyAction : offline.action,
                            perform: { if !model.reconnecting { model.reconnect() } }
                        )
                    }
                    if searching, !beside {
                        Field(label: "", text: $search, prompt: placeWords().searchComputers, autofocus: true)
                            .accessibilityLabel(placeWords().searchComputers)
                    }
                    if !page.chips.isEmpty { chips(page) }
                    VStack(spacing: 0) {
                        // The room there is, measured apart from the cards:
                        // one too wide would otherwise widen the page.
                        Color.clear.frame(maxWidth: .infinity).frame(height: 0)
                            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
                        if width > 0 { cards(page) }
                    }
                }
                .kitPage(max: Kit.pageWide)
                .animation(Motion.animation(.move), value: searching)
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

    // MARK: The Head

    private func head(_ page: HomePage) -> some View {
        PageHeader(page.title) {
            if beside {
                HStack(spacing: Kit.s8) {
                    if let all = page.openAll {
                        Button { model.start(all.flow) } label: { Label(all.label, systemImage: "square.split.2x1") }
                            .kitButton(.secondary)
                    }
                    AddButton()
                }
            } else {
                HStack(spacing: 0) {
                    if page.search || searching {
                        HeadIcon(symbol: "magnifyingglass", label: placeWords().search, on: searching) {
                            searching.toggle()
                            if !searching { search = "" }
                        }
                    }
                    AddButton(icon: true)
                }
            }
        }
    }

    // MARK: The Chips

    /// The groups, and on a phone Open All at their right: its page head
    /// has room for icons alone.
    private func chips(_ page: HomePage) -> some View {
        // At the accessibility sizes each has its own line.
        let layout = type.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: Kit.s16)) : AnyLayout(HStackLayout(spacing: Kit.s12))
        let beside = !self.beside && !type.isAccessibilitySize && page.openAll != nil
        return layout {
            Chips(
                chips: page.chips.map { Chip(id: $0.group, label: $0.label, chosen: $0.chosen) },
                menu: { model.groupMenus[$0] }, runsOut: !beside
            ) { model.homeGroup = $0 }
            if !self.beside, let all = page.openAll {
                Button { model.start(all.flow) } label: {
                    HStack(spacing: Kit.s8) {
                        Image(systemName: "square.split.2x1").font(.system(size: Kit.icon, weight: .regular))
                        Text(all.label).kit(.label).lineLimit(1)
                    }
                    .foregroundStyle(Kit.text)
                    .padding(.horizontal, Kit.s12)
                    .frame(minHeight: Tokens.Chips.touch)
                    .overlay(Kit.continuous(Kit.radiusControl).strokeBorder(Kit.borderStrong, lineWidth: Kit.border1))
                    .frame(minHeight: Kit.control)
                    .contentShape(Rectangle())
                }
                .buttonStyle(PressStyle())
                .fixedSize()
                .padding(.vertical, -(Kit.control - Tokens.Chips.touch) / 2)
            }
        }
    }

    // MARK: The Cards

    /// As many columns as fit cards of the kit's least width; two on a
    /// phone, and one at the accessibility text sizes.
    private var columns: Int {
        if type.isAccessibilitySize { return width >= Tokens.Lead.stackBelow ? 2 : 1 }
        let gap = Tokens.Layout.CardGrid.touch
        return max(2, min(Int(Tokens.Card.columnsMax), Int((width + gap) / (Tokens.Card.minWidth + gap))))
    }

    @ViewBuilder private func cards(_ page: HomePage) -> some View {
        let gap = Tokens.Layout.CardGrid.touch
        VStack(spacing: gap) {
            if let empty = page.empty {
                EmptyState(title: empty.title, text: empty.text, glyph: .desktop) {
                    if empty.add { AddButton() }
                }
            }
            if let lead = page.lead {
                LeadCard(card: lead, width: width)
                    .id(lead.name)
                    .transition(Motion.row)
            }
            if !page.noneFound.isEmpty {
                Text(page.noneFound).kit(.body).foregroundStyle(Kit.muted)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, Tokens.Layout.PagePhone.headInset)
            }
            let columns = columns
            let compact = (width - gap * CGFloat(columns - 1)) / CGFloat(columns) < Tokens.Card.minWidth
            ForEach(Array(stride(from: 0, to: page.cards.count, by: columns)), id: \.self) { start in
                // One row at one height, whatever a name's lines.
                HStack(alignment: .top, spacing: gap) {
                    ForEach(0..<columns, id: \.self) { column in
                        if start + column < page.cards.count {
                            let card = page.cards[start + column]
                            PictureCard(card: card, compact: compact).id(card.name)
                        } else {
                            Color.clear.frame(maxWidth: .infinity, maxHeight: 0)
                        }
                    }
                }
                .fixedSize(horizontal: false, vertical: true)
            }
        }
        .animation(Motion.animation(.move), value: page.cards.map(\.name))
        .frame(maxWidth: .infinity)
    }
}

// MARK: Page Head

/// A page's button in a phone's head: a bare 24 icon on the title's line, in
/// a finger's target.
struct HeadIcon: View {
    let symbol: String
    let label: String
    var on = false
    var enabled = true
    let press: () -> Void

    var body: some View {
        Button(action: press) {
            HeadGlyph(symbol: symbol, on: on)
        }
        .buttonStyle(PressStyle())
        .opacity(enabled ? 1 : Kit.disabledOpacity)
        .accessibilityLabel(label)
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

/// The icon itself, for a menu's label too. The last one's edge stands on
/// the head's right edge, its target reaching past it.
struct HeadGlyph: View {
    let symbol: String
    var on = false
    @Environment(\.accent) private var accent

    var body: some View {
        Image(systemName: symbol)
            .font(.system(size: 21, weight: .regular))
            .foregroundStyle(Kit.text)
            .frame(width: Kit.control, height: Kit.control)
            .background(on ? accent.soft : .clear, in: Kit.continuous(Kit.radiusControl))
            .contentShape(Rectangle())
    }
}

/// Add a Device: the Primary beside a sidebar, a plus in a phone's head. On
/// a device that isn't an admin it stays, greyed, and a tap says why: a touch
/// screen has no tooltip.
struct AddButton: View {
    var icon = false
    @EnvironmentObject private var model: AppModel

    var body: some View {
        if let add = model.fleetMenu?.add {
            let press = {
                if add.enabled {
                    model.start(add.flow)
                } else {
                    model.explain = AppModel.Explanation(title: add.label, text: add.why)
                }
            }
            if icon {
                HeadIcon(symbol: "plus", label: add.label, enabled: add.enabled, press: press)
                    .accessibilityHint(add.enabled ? "" : add.why)
                    .padding(.trailing, -(Kit.control - Kit.s24) / 2)
            } else {
                Button(action: press) { Label(add.label, systemImage: "plus") }
                    .kitButton(.primary)
                    .opacity(add.enabled ? 1 : Kit.disabledOpacity)
                    .accessibilityHint(add.enabled ? "" : add.why)
            }
        }
    }
}

// MARK: Chips

struct Chip: Hashable, Identifiable {
    /// The group's name, or what the filter calls itself.
    let id: String
    let label: String
    let chosen: Bool
}

/// A filter's choices in one row that scrolls sideways when it is full. A
/// group's has the group's menu under a long press.
struct Chips: View {
    let chips: [Chip]
    let menu: (String) -> GroupMenu?
    /// Nothing stands at its right: the row scrolls out past the page's edge.
    var runsOut = true
    let choose: (String) -> Void
    @EnvironmentObject private var model: AppModel
    @Environment(\.accent) private var accent

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: Tokens.Chips.gap) {
                ForEach(chips) { chip in
                    Button {
                        if !chip.chosen { Haptic.selection() }
                        choose(chip.id)
                    } label: {
                        Text(chip.label).kit(.label)
                            .lineLimit(1)
                            .foregroundStyle(chip.chosen ? accent.onAccent : Kit.muted)
                            .padding(.horizontal, Tokens.Chips.inset)
                            .frame(minHeight: Tokens.Chips.touch)
                            .background(chip.chosen ? accent.accent : Kit.quiet, in: Kit.continuous(Kit.radiusControl))
                            // A finger's target around it.
                            .frame(minHeight: Kit.control)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(PressStyle())
                    .accessibilityAddTraits(chip.chosen ? .isSelected : [])
                    .contextMenu {
                        if let menu = menu(chip.id) {
                            FlowMenuRow(entry: menu.rename, icon: "pencil")
                            FlowMenuRow(entry: menu.delete, icon: "trash")
                        }
                    }
                }
            }
            .animation(Motion.animation(.state), value: chips)
        }
        // Its chips stand on the page's edge.
        .scrollClipDisabled(runsOut)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.vertical, -(Kit.control - Tokens.Chips.touch) / 2)
    }
}

// MARK: Status Line

/// A computer's lamp and word, then the delay and what it is, in whole parts
/// as far as they fit.
struct StatusLine: View {
    let card: ComputerCard
    /// The status alone.
    var alone = false
    /// The word in the text color (the wide lead card).
    var strong = false
    /// A button beside it turns while the computer wakes: one spinner is
    /// enough, so this keeps its lamp.
    var buttonSpins = false

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: Kit.s8) {
            // On the first line's middle, whatever the text size.
            Text(verbatim: "X").kit(.small).hidden().frame(width: Kit.lamp)
                .overlay { if card.working, !buttonSpins { KitSpinner(size: 12) } else { Lamp(kind: card.lamp) } }
            if alone {
                words(0).lineLimit(2).fixedSize(horizontal: false, vertical: true)
            } else {
                ViewThatFits(in: .horizontal) {
                    ForEach((1...max(1, parts.count)).reversed(), id: \.self) { count in words(count).lineLimit(1) }
                    words(0).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .animation(Motion.animation(.state), value: card.status)
    }

    private var parts: [String] { (card.delay.isEmpty ? [] : [card.delay]) + (strong ? [] : card.line) }

    private func words(_ count: Int) -> some View {
        (Text(card.status).foregroundStyle(strong ? Kit.text : Kit.muted)
            + Text(verbatim: parts.prefix(count).map { " · \($0)" }.joined()).foregroundStyle(Kit.muted))
            .kit(.small)
    }
}

// MARK: Lead Card

/// Home's first card (brand/README.md, "Lead Card"): the computer used last.
/// In a narrow window its picture is on top and a press anywhere opens it;
/// where there is room its words and buttons stand beside the picture.
struct LeadCard: View {
    let card: ComputerCard
    /// The card's width.
    let width: CGFloat
    @EnvironmentObject private var workspace: Workspace
    @Environment(\.dynamicTypeSize) private var type
    @Environment(\.verticalSizeClass) private var height

    var body: some View {
        // Held sideways, a phone is short: the picture goes beside the words.
        if width >= Tokens.Lead.stackBelow || height == .compact {
            wide
        } else {
            stacked
        }
    }

    private var stacked: some View {
        let buttons = card.buttons.filter(\.isIcon)
        let below = type.isAccessibilitySize
        let room = below ? 0 : CGFloat(buttons.count) * (Kit.control + Kit.s8)
        return Button {
            workspace.perform(card.press, on: card.name)
        } label: {
            VStack(alignment: .leading, spacing: 0) {
                LastPictureView(
                    picture: card.picture, kind: card.kind,
                    radius: Kit.concentric(Kit.radiusLead, Tokens.Card.inset), glyph: Kit.s40 + Kit.s8)
                    .aspectRatio(Tokens.Lead.aspectStacked, contentMode: .fit)
                VStack(alignment: .leading, spacing: Kit.s2) {
                    Text(unbroken(card.label)).kit(.lead).foregroundStyle(Kit.text)
                        .lineLimit(2).minimumScaleFactor(0.85)
                    StatusLine(card: card, alone: type.isAccessibilitySize)
                }
                .frame(maxWidth: .infinity, minHeight: Kit.control, alignment: .leading)
                .padding(.trailing, room)
                .padding(.top, Tokens.Card.wordsTop + Kit.s2)
                .padding(.bottom, Tokens.Card.wordsBottom + Kit.s2)
                .padding(.horizontal, Tokens.Card.wordsInset)
                if below, !buttons.isEmpty { Color.clear.frame(height: Kit.control + Kit.s8) }
            }
        }
        .buttonStyle(CardButtonStyle(padding: .cardInset, radius: Kit.radiusLead))
        .accessibilityLabel(card.spoken)
        .contextMenu { ComputerMenu(name: card.name) }
        .overlay(alignment: below ? .bottomLeading : .bottomTrailing) {
            HStack(spacing: Kit.s8) {
                ForEach(buttons, id: \.label) { button in
                    Button { workspace.perform(button.act, on: card.name) } label: {
                        Image(systemName: button.icon)
                    }
                    .buttonStyle(SoftIconStyle())
                    .modifier(CardButtonState(button: button))
                }
            }
            .padding(.horizontal, Tokens.Card.inset + Tokens.Card.wordsInset)
            .padding(.bottom, Tokens.Card.inset + Tokens.Card.wordsBottom + Kit.s2)
        }
    }

    private var wide: some View {
        let inset = Tokens.Lead.inset
        let short = height == .compact
        // Held sideways the words keep a phone's margins.
        let padding = short ? Kit.s16 : Tokens.Lead.padding
        let picture = width * (short ? 0.5 : Tokens.Lead.pictureShare)
        return HStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 0) {
                StatusLine(card: card, strong: true, buttonSpins: card.main.busy)
                Text(unbroken(card.label)).kit(short ? .lead : .leadWide).foregroundStyle(Kit.text)
                    .lineLimit(2).minimumScaleFactor(0.6)
                    .padding(.top, short ? Kit.s4 : Kit.s12 + Kit.s2)
                ViewThatFits(in: .horizontal) {
                    ForEach((1...max(1, card.line.count)).reversed(), id: \.self) { count in
                        Text(card.line.prefix(count).joined(separator: " · ")).kit(.body).foregroundStyle(Kit.muted)
                            .lineLimit(1)
                    }
                }
                .padding(.top, Kit.s2)
                Spacer(minLength: Kit.s16)
                // Show Screen shows the screen, whatever was last in front there.
                Button { workspace.perform(card.main.act == .show ? .openScreen : card.main.act, on: card.name) } label: {
                    HStack(spacing: Kit.s8) {
                        Text(card.main.label)
                        Spacer(minLength: Kit.s8)
                        if !card.main.busy { Image(systemName: "arrow.right").font(.system(size: Kit.icon, weight: .medium)) }
                    }
                }
                .buttonStyle(
                    KitButtonStyle(kind: .primary, fill: true, busy: card.main.busy, height: Tokens.Lead.control))
                .modifier(CardButtonState(button: card.main))
                // Where the column is narrow, the words stay and the icons go.
                ViewThatFits(in: .horizontal) {
                    others(icons: true)
                    others(icons: false)
                }
                .padding(.top, Tokens.Lead.gap)
            }
            .padding(padding)
            .frame(maxWidth: .infinity, alignment: .leading)
            Button { workspace.perform(card.press, on: card.name) } label: {
                LastPictureView(
                    picture: card.picture, kind: card.kind, radius: Kit.concentric(Kit.radiusLead, inset),
                    glyph: Kit.s40 + Kit.s16)
            }
            .buttonStyle(PressStyle())
            // The main button says the same.
            .accessibilityHidden(true)
            .frame(width: max(0, picture - inset))
            .padding([.vertical, .trailing], inset)
        }
        .frame(minHeight: short ? 0 : Tokens.Lead.height)
        .fixedSize(horizontal: false, vertical: true)
        .background(Kit.surface, in: Kit.continuous(Kit.radiusLead))
        .overlay(Kit.continuous(Kit.radiusLead).strokeBorder(Kit.border, lineWidth: Kit.border1))
        .contextMenu { ComputerMenu(name: card.name) }
        .accessibilityElement(children: .contain)
    }

    /// Terminal, Files and More under the main button.
    private func others(icons: Bool) -> some View {
        HStack(spacing: Tokens.Lead.gap) {
            ForEach(card.buttons, id: \.label) { button in
                Button { workspace.perform(button.act, on: card.name) } label: {
                    HStack(spacing: Kit.s8) {
                        if icons { Image(systemName: button.icon) }
                        Text(button.label).fixedSize()
                    }
                }
                .buttonStyle(
                    KitButtonStyle(kind: .quiet, fill: true, leading: Kit.s8, trailing: Kit.s8, least: Kit.control))
                .modifier(CardButtonState(button: button))
            }
            Menu {
                ComputerMenu(name: card.name)
            } label: {
                Image(systemName: "ellipsis")
            }
            .buttonStyle(SoftIconStyle())
            .accessibilityLabel("\(placeWords().more): \(card.label)")
        }
    }
}

extension EdgeInsets {
    /// What a card with a picture keeps around it.
    static let cardInset = EdgeInsets(
        top: Tokens.Card.inset, leading: Tokens.Card.inset, bottom: Tokens.Card.inset, trailing: Tokens.Card.inset)
}

extension CardButton {
    /// It is drawn as an icon alone on a card; Wake keeps its word.
    var isIcon: Bool {
        switch act {
        case .wake, .nothing: return false
        default: return true
        }
    }

    var icon: String {
        switch act {
        case .openScreen, .show: return "display"
        case .openTerminal: return "terminal"
        case .browseFiles: return "folder"
        case .wake, .nothing: return "power"
        case .explain: return "questionmark.circle"
        }
    }
}

/// What a card's button says of itself besides its look.
private struct CardButtonState: ViewModifier {
    let button: CardButton

    func body(content: Content) -> some View {
        content
            .disabled(!button.enabled || button.busy)
            .accessibilityLabel(button.name)
            .accessibilityHint(button.why)
    }
}

/// An icon button with a Quiet button's soft fill: on the lead card.
struct SoftIconStyle: ButtonStyle {
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: Kit.iconTouch, weight: .regular))
            .foregroundStyle(Kit.text)
            .frame(width: Kit.control, height: Kit.control)
            .background(configuration.isPressed ? Kit.quietPressed : Kit.quiet, in: Kit.continuous(Kit.radiusRow))
            .contentShape(Rectangle())
            .opacity(enabled ? 1 : Kit.disabledOpacity)
            .kitPress(configuration.isPressed)
    }
}

// MARK: Picture Card

/// Each other computer on Home (brand/README.md, "Picture Card"): its
/// picture, its name and its status; a press anywhere does the one thing the
/// card is for. A phone's small card (`compact`) has More alone.
struct PictureCard: View {
    let card: ComputerCard
    let compact: Bool
    @EnvironmentObject private var workspace: Workspace
    @Environment(\.dynamicTypeSize) private var type

    /// What the buttons at the foot take of the name's line.
    private var room: CGFloat {
        if compact { return Kit.control - Kit.s8 }
        let icons = card.buttons.filter(\.isIcon).count
        let word: CGFloat = icons == 0 && !card.buttons.isEmpty ? 104 : 0
        return CGFloat(icons + 1) * Kit.control + word
    }

    var body: some View {
        Button {
            workspace.perform(card.press, on: card.name)
        } label: {
            VStack(alignment: .leading, spacing: 0) {
                LastPictureView(
                    picture: card.picture, kind: card.kind,
                    radius: Kit.concentric(Kit.radiusCard, Tokens.Card.inset),
                    glyph: compact ? Kit.s32 + Kit.s2 : Kit.s40 + Kit.s8)
                    .aspectRatio(compact ? Tokens.Card.aspectPhone : Tokens.Card.aspect, contentMode: .fit)
                VStack(alignment: .leading, spacing: Kit.s2) {
                    Text(unbroken(card.label)).kit(.heading).foregroundStyle(Kit.text)
                        .lineLimit(2).minimumScaleFactor(0.85)
                        .multilineTextAlignment(.leading)
                    StatusLine(
                        card: card, alone: compact || type.isAccessibilitySize,
                        buttonSpins: !compact && card.buttons.contains(where: \.busy))
                }
                .frame(maxWidth: .infinity, minHeight: Kit.control, alignment: .leading)
                .padding(.trailing, room)
                .padding(.top, compact ? Kit.s8 : Tokens.Card.wordsTop)
                .padding(.bottom, compact ? 0 : Tokens.Card.wordsBottom)
                .padding(.leading, Tokens.Card.wordsInset)
                Spacer(minLength: 0)
            }
        }
        .buttonStyle(CardButtonStyle(padding: .cardInset))
        .accessibilityLabel(card.spoken)
        // Touch and hold: the same menu, as a phone user expects.
        .contextMenu { ComputerMenu(name: card.name) }
        .overlay(alignment: .bottomTrailing) {
            HStack(spacing: 0) {
                if !compact {
                    ForEach(card.buttons, id: \.label) { button in
                        if button.isIcon {
                            Button { workspace.perform(button.act, on: card.name) } label: {
                                Image(systemName: button.icon)
                            }
                            .buttonStyle(IconButtonStyle(muted: true))
                            .modifier(CardButtonState(button: button))
                        } else {
                            Button { workspace.perform(button.act, on: card.name) } label: {
                                HStack(spacing: Kit.s8) {
                                    if !button.busy { Image(systemName: button.icon) }
                                    Text(button.label)
                                }
                            }
                            .buttonStyle(KitButtonStyle(kind: .quiet, busy: button.busy, leading: Kit.s12, trailing: Kit.s12))
                            .modifier(CardButtonState(button: button))
                            .fixedSize()
                        }
                    }
                }
                Menu {
                    ComputerMenu(name: card.name)
                } label: {
                    Image(systemName: "ellipsis")
                }
                .buttonStyle(IconButtonStyle(muted: true))
                .accessibilityLabel("\(placeWords().more): \(card.label)")
            }
            .padding(.trailing, compact ? 0 : Kit.s4)
            .padding(.bottom, Tokens.Card.inset + (compact ? 0 : Tokens.Card.wordsBottom))
        }
        .accessibilityElement(children: .contain)
    }
}
