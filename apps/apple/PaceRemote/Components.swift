import SwiftUI
import UIKit

// The kit's components (brand/README.md, "Components"), named as the kit
// names them, for the phone and the tablet: sized for a finger.

// MARK: Button

enum ButtonKind {
    /// The accent fill: one to a view.
    case primary
    /// The surface with a strong border.
    case secondary
    /// No fill, the text color.
    case quiet
    /// The red fill, only inside a confirmation.
    case danger
}

/// Buttons stacked one over another take the stack's width, so they read
/// as one column rather than three ragged widths.
private struct StackedButtonsKey: EnvironmentKey {
    static let defaultValue = false
}

extension EnvironmentValues {
    var stackedButtons: Bool {
        get { self[StackedButtonsKey.self] }
        set { self[StackedButtonsKey.self] = newValue }
    }
}

struct KitButtonStyle: ButtonStyle {
    let kind: ButtonKind
    var fill = false
    var busy = false
    /// A destructive action before its confirmation: a Secondary or Quiet
    /// button with its label in the danger's text color, never a fill.
    var destructive = false
    /// Its padding at each side: 16, or a Select's 12 and 8.
    var leading = Kit.s16
    var trailing = Kit.s16
    var height = Kit.control
    var least = Kit.buttonMin
    @Environment(\.accent) private var accent
    @Environment(\.isEnabled) private var enabled
    @Environment(\.stackedButtons) private var stacked
    @Environment(\.dynamicTypeSize) private var type

    func makeBody(configuration: Configuration) -> some View {
        let pressed = configuration.isPressed
        HStack(spacing: Kit.s8) {
            if busy {
                KitSpinner(color: foreground)
            }
            configuration.label
        }
        .kit(.labelStrong)
        // At the accessibility sizes a label wraps rather than being cut.
        .lineLimit(type.isAccessibilitySize ? 3 : 1)
        .multilineTextAlignment(.center)
        .padding(.vertical, type.isAccessibilitySize ? Kit.s8 : 0)
        .foregroundStyle(foreground)
        .padding(.leading, leading)
        .padding(.trailing, trailing)
        .frame(minWidth: least, minHeight: height)
        .frame(maxWidth: fill || stacked ? .infinity : nil)
        .background(background(pressed), in: Kit.continuous(Kit.radiusControl))
        .overlay {
            if kind == .secondary {
                Kit.continuous(Kit.radiusControl).strokeBorder(Kit.borderStrong, lineWidth: Kit.border1)
            }
        }
        .contentShape(Kit.continuous(Kit.radiusControl))
        .opacity(enabled ? 1 : Kit.disabledOpacity)
        .kitPress(pressed)
    }

    private var foreground: Color {
        switch kind {
        case .primary: return accent.onAccent
        case .secondary, .quiet: return destructive ? Kit.dangerText : Kit.text
        case .danger: return Kit.onDanger
        }
    }

    private func background(_ pressed: Bool) -> Color {
        switch kind {
        case .primary: return pressed ? accent.hover : accent.accent
        case .secondary: return pressed ? Kit.rowHover : Kit.surface
        // Under a finger nothing hovers, so a Quiet button keeps the soft
        // fill at rest and reads as a button, not as text
        // (brand/README.md, "Button").
        case .quiet: return pressed ? Kit.quietPressed : Kit.quiet
        case .danger: return pressed ? Kit.dangerHover : Kit.danger
        }
    }
}

extension View {
    func kitButton(
        _ kind: ButtonKind, fill: Bool = false, busy: Bool = false, destructive: Bool = false
    ) -> some View {
        buttonStyle(KitButtonStyle(kind: kind, fill: fill, busy: busy, destructive: destructive))
    }
}

/// Buttons side by side (a banner's answer and its other way, Copy and
/// Share): one height, equal widths filling the row, in the order given;
/// when a label would not fit its share, each takes the full width, one
/// under another (brand/README.md, "Button Groups and Choice Rows").
struct ButtonRow<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        ViewThatFits(in: .horizontal) {
            EqualRow { content }
                .environment(\.stackedButtons, true)
                .fixedSize(horizontal: false, vertical: true)
            VStack(spacing: Kit.s8) { content }
                .environment(\.stackedButtons, true)
        }
    }
}

/// Buttons side by side at one width, filling the row. Asked how wide it
/// would be, it says as wide as it takes for the longest label to stand whole
/// in its share, so what picks between it and a column never cuts one.
struct EqualRow: Layout {
    private static let gap = Kit.s8

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let gaps = Self.gap * CGFloat(max(0, subviews.count - 1))
        let widest = subviews.map { $0.sizeThatFits(.unspecified).width }.max() ?? 0
        let whole = widest * CGFloat(subviews.count) + gaps
        let width = max(whole, proposal.width ?? whole)
        let each = share(width, subviews.count)
        let tallest = subviews.map { $0.sizeThatFits(ProposedViewSize(width: each, height: nil)).height }.max() ?? 0
        return CGSize(width: width, height: tallest)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let each = share(bounds.width, subviews.count)
        for (at, button) in subviews.enumerated() {
            button.place(
                at: CGPoint(x: bounds.minX + CGFloat(at) * (each + Self.gap), y: bounds.minY),
                proposal: ProposedViewSize(width: each, height: bounds.height))
        }
    }

    private func share(_ width: CGFloat, _ count: Int) -> CGFloat {
        max(0, (width - Self.gap * CGFloat(max(0, count - 1))) / CGFloat(max(1, count)))
    }
}

/// An icon alone as a button: 44 square under a finger, the icon at the
/// text's size; on (Mute, Trackpad) it has the accent-soft fill.
struct IconButtonStyle: ButtonStyle {
    var on = false
    var radius = Kit.radiusControl
    /// Beside words that lead (a card's buttons): in the muted color.
    var muted = false
    @Environment(\.accent) private var accent
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: muted ? Tokens.Size.iconPlace : Kit.iconTouch, weight: .regular))
            .symbolRenderingMode(.monochrome)
            .foregroundStyle(on ? accent.text : (muted ? Kit.muted : Kit.text))
            .frame(minWidth: Kit.control, minHeight: Kit.control)
            .background {
                EdgeFill(
                    fill: configuration.isPressed ? Kit.rowHover : (on ? accent.soft : .clear),
                    radius: radius
                )
            }
            .contentShape(Rectangle())
            .opacity(enabled ? 1 : Kit.disabledOpacity)
            .kitPress(configuration.isPressed)
    }
}

// MARK: Along the Screen's Edge

/// A fill for what can run along the screen's edge: its corners there turn
/// about the screen's own, and elsewhere they are `radius` (brand/README.md,
/// "Concentric Corners"). `ConcentricRectangle` on iOS 26 and later, which
/// knows the real corner; the same math on the kit's table before that.
struct EdgeFill<Fill: ShapeStyle>: View {
    let fill: Fill
    var radius: CGFloat = Kit.radiusBar
    /// A 1-point border inside its edge.
    var border: Color?
    @State private var corners: RectangleCornerRadii?

    var body: some View {
        if #available(iOS 26.0, *) {
            let shape = ConcentricRectangle(corners: .concentric(minimum: .fixed(radius)), isUniform: false)
            ZStack {
                shape.fill(fill)
                if let border {
                    // Twice the width, with its outer half clipped away:
                    // this shape cannot be inset.
                    shape.stroke(border, lineWidth: Kit.border1 * 2).clipShape(shape)
                }
            }
        } else {
            let shape = UnevenRoundedRectangle(
                cornerRadii: corners ?? RectangleCornerRadii(
                    topLeading: radius, bottomLeading: radius, bottomTrailing: radius, topTrailing: radius),
                style: .continuous)
            ZStack {
                shape.fill(fill)
                if let border { shape.strokeBorder(border, lineWidth: Kit.border1) }
            }
            .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: {
                corners = Kit.edgeCorners(of: $0, radius: radius)
            }
        }
    }
}

// MARK: Figure

/// A number that changes in place (brand/README.md, "Type"): both faces'
/// digits are one width, so what is held here is the field, at the width of
/// its longest usual value, and its neighbors stay where they are. Beside
/// what it measures it starts at its left; in a column, `.trailing`.
struct Figure: View {
    let text: String
    var widest = "000 ms"
    var style: TypeStyle = .code
    var alignment: Alignment = .leading

    var body: some View {
        ZStack(alignment: alignment) {
            Text(verbatim: widest).hidden()
            Text(verbatim: text)
        }
        .kit(style)
    }
}

// MARK: Spinner

/// The kit's spinner (brand/README.md, "Progress"): an open arc, 1.5
/// points wide, turning steadily; 18 across on a button or a line, 12 in
/// a lamp's place. The one thing that loops: a turn a second, or one in
/// three with Reduce Motion on.
struct KitSpinner: View {
    var size: CGFloat = 18
    var color: Color = Kit.muted
    @State private var turning = false

    var body: some View {
        Circle()
            .trim(from: 0, to: 0.75)
            .stroke(color, style: StrokeStyle(lineWidth: 1.5, lineCap: .round))
            .padding(0.75)
            .frame(width: size, height: size)
            .rotationEffect(.degrees(turning ? 360 : 0))
            .animation(.linear(duration: Motion.spinnerTurn).repeatForever(autoreverses: false), value: turning)
            .onAppear { turning = true }
            .accessibilityLabel("Working")
    }
}

// MARK: Lamp and Status

/// The lamp's kinds are the core's (`pace_client::flow::LampKind`: live,
/// idle, warning, failed), so a flow's lamp is drawn as it is given.
extension LampKind {
    var color: Color {
        switch self {
        case .live: return Kit.live
        case .good: return Kit.muted
        case .idle: return Kit.idle
        case .warning: return Kit.warning
        case .failed: return Kit.danger
        }
    }

    var uiColor: UIColor {
        switch self {
        case .live: return KitUI.live
        case .good: return KitUI.muted
        case .idle: return KitUI.faint
        case .warning: return KitUI.warning
        case .failed: return KitUI.danger
        }
    }

    /// A lamp drawn as an image, for the Session Bar's menu, which draws its
    /// own labels and is dark in both themes.
    var image: UIImage {
        let size = CGSize(width: Kit.lamp, height: Kit.lamp)
        let color = uiColor.resolvedColor(with: UITraitCollection(userInterfaceStyle: .dark))
        return UIGraphicsImageRenderer(size: size).image { _ in
            color.setFill()
            UIBezierPath(ovalIn: CGRect(origin: .zero, size: size)).fill()
        }.withRenderingMode(.alwaysOriginal)
    }
}

/// An 8-point dot (steady: it never pulses), or a quiet muted check mark
/// for `.good` (passed/complete states, never signal green).
struct Lamp: View {
    let kind: LampKind

    var body: some View {
        if kind == .good {
            Image(systemName: "checkmark")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(Kit.muted)
                .frame(width: 12, height: 12)
                .accessibilityHidden(true)
        } else {
            Circle()
                .fill(kind.color)
                .frame(width: Kit.lamp, height: Kit.lamp)
                .animation(Motion.animation(.state), value: kind)
                .accessibilityHidden(true)
        }
    }
}

/// A lamp and its word, with nothing behind it.
struct Status: View {
    let kind: LampKind
    let word: String
    /// Something is under way: the spinner in the lamp's place.
    var working = false
    /// The other words this status shows at other times. It keeps the
    /// width of the longest, so a status in a row is never cut short
    /// (Checking, on an iPad) and the lamps down a list stay in line as
    /// the words change.
    var among: [String] = []
    /// On a line of its own (a card at the accessibility sizes): the word
    /// may take a second line rather than push the card past the screen.
    var wraps = false

    var body: some View {
        HStack(spacing: Kit.s8) {
            if working { KitSpinner(size: 12).accessibilityHidden(true) } else { Lamp(kind: kind) }
            if wraps {
                Text(word).kit(.status).foregroundStyle(kind == .good ? Kit.muted : Kit.text)
                    .lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
            } else {
                fixedWord
            }
        }
        .accessibilityElement(children: .combine)
    }

    private var fixedWord: some View {
        ZStack(alignment: .leading) {
            ForEach(among, id: \.self) { other in
                Text(other).kit(.status).hidden().accessibilityHidden(true)
            }
            // A word changing in place crossfades with its lamp.
            Text(word).kit(.status).foregroundStyle(kind == .good ? Kit.muted : Kit.text)
                .contentTransition(.opacity)
                .animation(Motion.animation(.state), value: word)
        }
        // Whole, always: what is beside it gives way.
        .lineLimit(1)
        .fixedSize()
    }
}

// MARK: Card

/// A surface with a 1-point border and the card's corner.
struct Card<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        content
            .padding(Kit.cardPadding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Kit.surface, in: Kit.continuous(Kit.radiusCard))
            .overlay(Kit.continuous(Kit.radiusCard).strokeBorder(Kit.border, lineWidth: Kit.border1))
    }
}

/// A card that opens something: pressed, its border is the strong one and
/// its surface the hover surface.
struct CardButtonStyle: ButtonStyle {
    var padding = EdgeInsets(
        top: Kit.cardPadding, leading: Kit.cardPadding, bottom: Kit.cardPadding, trailing: Kit.cardPadding)
    var radius = Kit.radiusCard

    func makeBody(configuration: Configuration) -> some View {
        let pressed = configuration.isPressed
        configuration.label
            .padding(padding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(pressed ? Kit.surfaceHover : Kit.surface, in: Kit.continuous(radius))
            .overlay(
                Kit.continuous(radius)
                    .strokeBorder(pressed ? Kit.borderStrong : Kit.border, lineWidth: Kit.border1)
            )
            .contentShape(Kit.continuous(radius))
            .kitPress(pressed)
    }
}

/// Each machine drawn by kind, as an outline in a 40 sunken square.
struct DeviceGlyph: View {
    var kind: KitIcon.Name = .desktop

    var body: some View {
        KitIcon(kind)
            .foregroundStyle(Kit.text)
            .frame(width: Kit.glyph, height: Kit.glyph)
            .background(Kit.sunken, in: Kit.continuous(Kit.radiusControl))
            .accessibilityHidden(true)
    }
}

/// A role's badge (brand/README.md, "Role Badge"): its icon and its name,
/// for the roles that differ from most; nothing for Standard.
struct RoleBadge: View {
    let role: FleetRole

    var body: some View {
        let words = roleWords(role: role)
        if words.badge {
            HStack(spacing: Kit.s4) {
                KitIcon(role == .admin ? .key : .inbound, size: Kit.s12)
                    .accessibilityHidden(true)
                Text(words.label).kit(.small).lineLimit(1)
            }
            .foregroundStyle(Kit.text)
            .padding(.horizontal, Kit.s4 + Kit.s2)
            .padding(.vertical, 1)
            .background(Kit.sunken, in: Kit.continuous(Kit.radiusKey))
            .overlay(Kit.continuous(Kit.radiusKey).strokeBorder(Kit.border, lineWidth: Kit.border1))
            .fixedSize()
            .accessibilityElement(children: .combine)
        }
    }
}

/// An icon as the Session Bar sets it (brand/README.md: every icon in a
/// row is the same size in the same box). Symbols carry different margins
/// and proportions, so what is measured is the ink: cropped to it, then
/// brought to one height, or one width for a wide icon.
struct BarIcon: View {
    private let image: UIImage

    init(_ name: String) { image = InkedIcon.symbol(name) }
    init(kit name: KitIcon.Name) { image = InkedIcon.kit(name) }

    var body: some View {
        Image(uiImage: image)
            .renderingMode(.template)
            .resizable()
            .scaledToFit()
            .frame(maxWidth: 28, maxHeight: 16)
            .frame(width: 28, height: Kit.iconTouch)
    }
}

/// Icons cropped to their ink, once each.
@MainActor private enum InkedIcon {
    static var made: [String: UIImage] = [:]

    static func symbol(_ name: String) -> UIImage {
        if let done = made[name] { return done }
        let config = UIImage.SymbolConfiguration(pointSize: 60, weight: .regular)
        let image = UIImage(systemName: name, withConfiguration: config) ?? UIImage()
        let inked = cropped(image.withTintColor(.black, renderingMode: .alwaysOriginal))
        made[name] = inked
        return inked
    }

    static func kit(_ name: KitIcon.Name) -> UIImage {
        let key = "kit.\(name)"
        if let done = made[key] { return done }
        let renderer = ImageRenderer(content: KitIcon(name, size: 60).foregroundStyle(.black))
        renderer.scale = 1
        let inked = cropped(renderer.uiImage ?? UIImage())
        made[key] = inked
        return inked
    }

    private static func cropped(_ image: UIImage) -> UIImage {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        let size = image.size
        let flat = UIGraphicsImageRenderer(size: size, format: format).image { _ in
            image.draw(at: .zero)
        }
        guard let cg = flat.cgImage else { return image }
        let (w, h) = (cg.width, cg.height)
        var alpha = [UInt8](repeating: 0, count: w * h)
        let drew: Bool = alpha.withUnsafeMutableBytes { bytes in
            guard let context = CGContext(
                data: bytes.baseAddress, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w,
                space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.alphaOnly.rawValue)
            else { return false }
            context.draw(cg, in: CGRect(x: 0, y: 0, width: w, height: h))
            return true
        }
        guard drew else { return image }
        var (left, right, top, bottom) = (w, -1, h, -1)
        for y in 0..<h {
            for x in 0..<w where alpha[y * w + x] > 40 {
                (left, right) = (min(left, x), max(right, x))
                (top, bottom) = (min(top, y), max(bottom, y))
            }
        }
        guard right >= left, bottom >= top,
            let ink = cg.cropping(to: CGRect(x: left, y: top, width: right - left + 1, height: bottom - top + 1))
        else { return image }
        return UIImage(cgImage: ink, scale: 1, orientation: .up).withRenderingMode(.alwaysTemplate)
    }
}

/// The kit's own outline icons where SF Symbols has none in outline form
/// (its screens are filled): drawn on the kit's 20-unit grid with a
/// 1.5-unit stroke and round ends, from the same points as the desktop
/// app's (`crates/pace-app/src/widgets.rs`, `crates/pace-viewer/src/kit.rs`).
struct KitIcon: View {
    enum Name { case desktop, laptop, server, phone, tablet, monitors, statistics, addScreen, key, inbound }
    let name: Name
    var size: CGFloat = Kit.iconTouch

    init(_ name: Name, size: CGFloat = Kit.iconTouch) {
        self.name = name
        self.size = size
    }

    var body: some View {
        IconPath(name: name)
            .stroke(style: StrokeStyle(lineWidth: 1.5 * size / 20, lineCap: .round, lineJoin: .round))
            .frame(width: size, height: size)
    }

    /// The icon as an image for a system menu, which draws only images.
    @MainActor static func menuImage(_ name: Name) -> UIImage {
        let renderer = ImageRenderer(content: KitIcon(name, size: 20).foregroundStyle(.black))
        renderer.scale = 3
        return (renderer.uiImage ?? UIImage()).withRenderingMode(.alwaysTemplate)
    }

    private struct IconPath: Shape {
        let name: Name

        func path(in rect: CGRect) -> Path {
            let u = rect.width / 20
            func p(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: rect.minX + x * u, y: rect.minY + y * u) }
            func box(_ x0: CGFloat, _ y0: CGFloat, _ x1: CGFloat, _ y1: CGFloat, _ r: CGFloat) -> Path {
                Path(roundedRect: CGRect(origin: p(x0, y0), size: CGSize(width: (x1 - x0) * u, height: (y1 - y0) * u)), cornerRadius: r * u)
            }
            var path = Path()
            func line(_ pts: [(CGFloat, CGFloat)]) {
                path.addLines(pts.map { p($0.0, $0.1) })
            }
            switch name {
            case .desktop:
                path.addPath(box(2.5, 3.5, 17.5, 13.5, 2.5))
                line([(7, 17), (13, 17)])
                line([(10, 13.5), (10, 17)])
            case .laptop:
                path.addPath(box(4, 4.5, 16, 12.5, 2))
                line([(2, 15.5), (18, 15.5)])
            case .server:
                path.addPath(box(3, 3, 17, 9, 2))
                path.addPath(box(3, 11, 17, 17, 2))
                path.addEllipse(in: CGRect(origin: p(5.1, 5.1), size: CGSize(width: 1.8 * u, height: 1.8 * u)))
                path.addEllipse(in: CGRect(origin: p(5.1, 13.1), size: CGSize(width: 1.8 * u, height: 1.8 * u)))
            case .phone:
                path.addPath(box(6, 2.5, 14, 17.5, 2.5))
                line([(9, 15), (11, 15)])
            case .tablet:
                path.addPath(box(3.5, 2.5, 16.5, 17.5, 2.5))
                line([(9, 15), (11, 15)])
            case .monitors:
                // Two screens of different sizes on one desk line.
                path.addPath(box(1.5, 3.5, 11.5, 11, 1.5))
                path.addPath(box(13, 6.5, 18.5, 11, 1.25))
                line([(6.5, 11), (6.5, 15.5)])
                line([(15.75, 11), (15.75, 15.5)])
                line([(2.5, 15.5), (17.5, 15.5)])
            case .addScreen:
                // One screen on its stand with a plus in it.
                path.addPath(box(2, 3.5, 18, 13.5, 1.5))
                line([(10, 13.5), (10, 16.5)])
                line([(6.5, 16.5), (13.5, 16.5)])
                line([(10, 6), (10, 11)])
                line([(7.5, 8.5), (12.5, 8.5)])
            case .key:
                path.addEllipse(in: CGRect(origin: p(3, 10), size: CGSize(width: 7 * u, height: 7 * u)))
                line([(9, 11), (16.5, 3.5)])
                line([(13.5, 6.5), (16, 9)])
            case .inbound:
                // Host Only: an arrow going in and none coming out.
                line([(2.5, 10), (12, 10)])
                line([(8.5, 6.5), (12, 10), (8.5, 13.5)])
                line([(11.5, 3.5), (16.5, 3.5), (16.5, 16.5), (11.5, 16.5)])
            case .statistics:
                // A pulse line: the Meter beside it is the bars.
                line([(2, 10.5), (6, 10.5), (8, 5), (11.5, 15.5), (13.5, 10.5), (18, 10.5)])
            }
            return path
        }
    }
}

// MARK: Settings Row

/// A label with its control at the right, on one line, and the sentence
/// about it under both at the row's full width, so a long one never runs
/// down a narrow column beside the control. At the accessibility text
/// sizes the control goes under the label, at the left.
struct SettingsRow<Control: View>: View {
    let label: String
    var detail: String?
    @ViewBuilder let control: Control
    @Environment(\.dynamicTypeSize) private var type

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if type.isAccessibilitySize {
                VStack(alignment: .leading, spacing: Kit.s8) {
                    Text(unbroken(label)).kit(.label).foregroundStyle(Kit.text)
                        .fixedSize(horizontal: false, vertical: true)
                    control
                }
                .padding(.bottom, detail == nil ? 0 : Kit.s8)
            } else {
                HStack(alignment: .center, spacing: Kit.s16) {
                    Text(unbroken(label)).kit(.label).foregroundStyle(Kit.text)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    control
                }
                .frame(minHeight: Kit.control)
            }
            if let detail {
                sentence(detail).kit(.small).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.top, type.isAccessibilitySize ? 0 : Kit.s2)
            }
        }
        .accessibilityElement(children: .contain)
    }
}

/// A group of settings rows in a card, under its name.
struct SettingsGroup<Content: View>: View {
    let title: String
    var footer: String?
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: Kit.s8) {
            // The heading above its card, never inside (brand/README.md,
            // "Settings Row"), on the page's one left edge.
            Text(title).kit(.heading).foregroundStyle(Kit.text)
                .accessibilityAddTraits(.isHeader)
            Card {
                VStack(alignment: .leading, spacing: Kit.s16) {
                    content
                }
            }
            if let footer {
                sentence(footer).kit(.small).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

/// A choice from a short list: a Secondary button with a chevron that
/// opens a menu with a check beside the chosen row. The selects of one
/// group share one width (`group`: every choice in the group's selects),
/// so they line up.
struct Select<Value: Hashable & Identifiable>: View {
    let options: [Value]
    @Binding var selection: Value
    let name: (Value) -> String
    var group: [String] = []

    var body: some View {
        Menu {
            Picker(selection: $selection) {
                ForEach(options) { option in
                    Text(name(option)).tag(option)
                }
            } label: {
                EmptyView()
            }
        } label: {
            HStack(spacing: Kit.s8) {
                ZStack(alignment: .leading) {
                    // The group's longest choice, unseen, sets the width.
                    ZStack(alignment: .leading) {
                        ForEach(group + options.map(name), id: \.self) { Text($0) }
                    }
                    .hidden()
                    Text(name(selection))
                }
                Image(systemName: "chevron.down").font(.system(size: 11, weight: .medium))
            }
        }
        .buttonStyle(KitButtonStyle(kind: .secondary, leading: Kit.s12, trailing: Kit.s8))
        .onChange(of: selection) { _, _ in Haptic.selection() }
    }
}

/// A button's label as wide as the selects of its group (`Select`), so
/// a row's button (Set Up…, View) and the selects down a page share one
/// width. Use with `rowButton`.
struct GroupWidthLabel: View {
    let title: String
    let group: [String]

    var body: some View {
        ZStack {
            ForEach(group, id: \.self) { Text($0) }.hidden()
            Text(title)
        }
    }
}

extension View {
    /// A row's Secondary button, at its group's select width: a select's
    /// 12 and 8 of padding and its chevron's 19, shared on both sides so
    /// the label stays centered.
    func rowButton() -> some View {
        buttonStyle(KitButtonStyle(kind: .secondary, leading: 19.5, trailing: 19.5))
    }
}

// MARK: Field

/// Label above, a 44-tall control with a strong border, hint or error
/// below.
struct Field: View {
    let label: String
    @Binding var text: String
    var prompt = ""
    var hint: String?
    var error: String?
    var mono = false
    /// An address or a link: the keyboard with `.`, `/` and `:` on it.
    var url = false
    /// A secret (a recovery code): drawn as dots, never as itself, and
    /// never put on the pasteboard by the field. Show and Hide beside it
    /// let a long one be checked.
    var secure = false
    /// A join code: letters come as capitals, as the code is shown.
    var capitals = false
    /// A name: each word starts with a capital as it is typed.
    var words = false
    /// The sheet's one field: it takes the keyboard when the sheet opens.
    var autofocus = false
    /// Its icon before the words: a search field's.
    var symbol: String?
    @FocusState private var focused: Bool
    @State private var shown = false
    @Environment(\.revealField) private var reveal

    /// What a scroll view scrolls to while this field has the keyboard.
    private var anchor: String { "field:\(label)" }

    var body: some View {
        VStack(alignment: .leading, spacing: Kit.s4) {
            if !label.isEmpty {
                Text(unbroken(label)).kit(.label).foregroundStyle(Kit.text)
            }
            HStack(spacing: 0) {
                if let symbol {
                    Image(systemName: symbol).font(.system(size: Kit.icon, weight: .regular)).foregroundStyle(Kit.muted)
                        .padding(.leading, Kit.s12)
                        .accessibilityHidden(true)
                }
                Group {
                    if secure && !shown {
                        SecureField("", text: $text, prompt: Text(prompt).foregroundStyle(Kit.faint))
                    } else {
                        TextField("", text: $text, prompt: Text(prompt).foregroundStyle(Kit.faint))
                    }
                }
                .focused($focused)
                .font(mono ? TypeStyle.code.font : TypeStyle.body.font)
                .foregroundStyle(Kit.text)
                .textInputAutocapitalization(capitals ? .characters : (words ? .words : .never))
                .autocorrectionDisabled()
                .keyboardType(url ? .URL : (capitals || mono ? .asciiCapable : .default))
                .textContentType(url ? .URL : nil)
                .padding(.leading, symbol == nil ? Kit.s12 : Kit.s8)
                .padding(.trailing, secure ? 0 : Kit.s12)
                .frame(minHeight: Kit.control)
                .accessibilityLabel(label)
                if secure {
                    Button {
                        let had = focused
                        shown.toggle()
                        if had { DispatchQueue.main.async { focused = true } }
                    } label: {
                        Image(systemName: shown ? "eye.slash" : "eye")
                            .font(.system(size: Kit.icon, weight: .regular))
                            .foregroundStyle(Kit.muted)
                            .frame(width: Kit.control, height: Kit.control)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(PressStyle())
                    .accessibilityLabel(shown ? "Hide \(label)" : "Show \(label)")
                }
            }
            .background(Kit.surface, in: Kit.continuous(Kit.radiusControl))
            .overlay(
                Kit.continuous(Kit.radiusControl)
                    .strokeBorder(error == nil ? Kit.borderStrong : Kit.danger, lineWidth: Kit.border1)
            )
            if let error {
                sentence(error).kit(.small).foregroundStyle(Kit.dangerText)
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
            } else if let hint {
                sentence(hint).kit(.small).foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .id(anchor)
        // With the keyboard up, the field and what is said under it scroll
        // into view above the keyboard and a sheet's pinned buttons.
        .onChange(of: focused) { _, now in
            if now { reveal?(anchor) }
        }
        .onAppear {
            guard autofocus else { return }
            // After the sheet has risen: a field focused mid-presentation
            // brings the keyboard up under the sheet's own motion.
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.45) { focused = true }
        }
    }
}

private struct RevealFieldKey: EnvironmentKey {
    static let defaultValue: ((String) -> Void)? = nil
}

extension EnvironmentValues {
    /// Scrolls the scroll view around a field to it, by its anchor, once
    /// the keyboard is up.
    var revealField: ((String) -> Void)? {
        get { self[RevealFieldKey.self] }
        set { self[RevealFieldKey.self] = newValue }
    }
}

extension View {
    /// Inside a `ScrollViewReader`: a field that takes the keyboard is
    /// scrolled into view once the keyboard and what rides on it are up.
    func revealsFields(_ proxy: ScrollViewProxy) -> some View {
        environment(\.revealField) { anchor in
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.4) {
                withAnimation(Motion.animation(.move)) { proxy.scrollTo(anchor, anchor: .center) }
            }
        }
    }
}

/// The small Copy button inside a field or a code block: it reads
/// "Copied" for two seconds.
struct CopyButton: View {
    var name = "Copy"
    /// What it copies, made when it is pressed.
    let text: () -> String
    @State private var copied = false

    init(text: String, name: String = "Copy") {
        self.text = { text }
        self.name = name
    }

    /// Copy for AI: a problem in words for an assistant or a bug report,
    /// with no names or addresses in it.
    init(forAi text: @escaping () -> String) {
        self.text = text
        name = forAiWords().label
    }

    /// The Quiet small button (brand/README.md, "Settings Row"): the Copy
    /// icon and the word, in the text color, no border or fill of its own;
    /// it reads Copied for two seconds. The same on every platform.
    var body: some View {
        Button {
            UIPasteboard.general.string = text()
            // The label crossfades to Copied, and back after two seconds.
            withAnimation(Motion.animation(.state)) { copied = true }
            DispatchQueue.main.asyncAfter(deadline: .now() + Motion.copiedMs / 1000) {
                withAnimation(Motion.animation(.state)) { copied = false }
            }
        } label: {
            HStack(spacing: Kit.s8) {
                Image(systemName: copied ? "checkmark" : "doc.on.doc").font(.system(size: Kit.icon * 0.875))
                    .contentTransition(.opacity)
                Text(copied ? "Copied" : name).kit(.labelStrong)
                    .lineLimit(1)
                    .contentTransition(.opacity)
            }
            .fixedSize(horizontal: true, vertical: false)
            .foregroundStyle(Kit.text)
            .padding(.horizontal, Kit.s8)
            .frame(minWidth: Kit.control, minHeight: Kit.control)
            .contentShape(Rectangle())
        }
        .buttonStyle(PressStyle())
        .accessibilityLabel(copied ? "Copied" : name)
    }
}

/// A button that draws itself and takes only the kit's press: at once,
/// sinking under a finger, eased back.
struct PressStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.kitPress(configuration.isPressed)
    }
}

// MARK: Code Block

/// Mono on the sunken surface with a Copy button at the top right. A
/// command to run is one line with nothing else on it.
struct CodeBlock: View {
    let code: String
    /// Shown large in a sheet of its own when tapped (`LargeCodeSheet`).
    var large: LargeCode?
    /// A key's fingerprint: the narrow Mono cut, so it is compared whole.
    var fingerprint = false
    @State private var showing: LargeCode?

    var body: some View {
        let singleLine = !code.contains("\n")
        HStack(alignment: singleLine ? .center : .top, spacing: Kit.s8) {
            if let large {
                Button {
                    Haptic.selection()
                    showing = large
                } label: {
                    HStack(alignment: .firstTextBaseline, spacing: Kit.s8) {
                        codeText
                        Image(systemName: "viewfinder")
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(Kit.muted)
                    }
                    .contentShape(Rectangle())
                    .accessibilityHidden(true)
                }
                .buttonStyle(PressStyle())
                .accessibilityLabel("\(large.title): \(code)")
                .accessibilityHint("Shows it large.")
            } else {
                codeText.textSelection(.enabled)
            }
            // Laid out at the button's 24, its 44-point target reaching
            // into the block's padding.
            CopyButton(text: code)
                .padding(.vertical, -(Kit.control - Kit.controlInline) / 2)
        }
        .padding(.horizontal, Kit.s16)
        .padding(.vertical, singleLine ? Kit.s12 : Kit.s16)
        .background(Kit.sunken, in: Kit.continuous(Kit.radiusPanel))
        .overlay(Kit.continuous(Kit.radiusPanel).strokeBorder(Kit.border, lineWidth: Kit.border1))
        .sheet(item: $showing) { LargeCodeSheet(code: $0).kitSheet() }
    }

    private var codeText: some View {
        // A grouped code breaks only between its groups.
        Text(verbatim: large != nil && code.contains("-") ? breaksBetweenGroups(code) : code)
            .kit(fingerprint ? .fingerprint : .code)
            .foregroundStyle(Kit.text)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// A code in groups (`fqh7-myxe-…`) that may wrap only after a group's
/// hyphen, never inside a group.
func breaksBetweenGroups(_ code: String) -> String {
    code.split(separator: "-", omittingEmptySubsequences: false)
        .map { group in group.map(String.init).joined(separator: "\u{2060}") }
        .joined(separator: "-\u{200B}")
}

// MARK: Large Code

/// A code in large print, as the shared core sets it (`LargeCode`,
/// `pace_client::kit`): what opens it only shows it.
extension LargeCode: Identifiable {
    public var id: String { title + copy }
}

/// A code shown large in a sheet of its own: to read across a room, to
/// type on another device, or to compare side by side. Its lines, its QR
/// code and its words are the core's.
struct LargeCodeSheet: View {
    let code: LargeCode
    @Environment(\.dismiss) private var dismiss
    @State private var copied = false
    @State private var height: CGFloat = 0

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: Kit.s20) {
                    if !code.intro.isEmpty {
                        sentence(code.intro).kit(.body).foregroundStyle(Kit.muted)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    VStack(spacing: Kit.s16) {
                        if let qr = code.qr {
                            QRPanel(text: qr, width: 260).accessibilityLabel("QR Code")
                        }
                        if !code.lines.isEmpty {
                            VStack(spacing: Kit.s8) {
                                ForEach(Array(code.lines.enumerated()), id: \.offset) { _, line in
                                    Text(verbatim: line)
                                        .kit(.pairing)
                                        .foregroundStyle(Kit.text)
                                        .lineLimit(1)
                                        .minimumScaleFactor(0.4)
                                }
                            }
                            .textSelection(.enabled)
                            .accessibilityElement(children: .combine)
                            .accessibilityLabel("\(code.title) \(code.copy)")
                        }
                        if !code.note.isEmpty {
                            // What holds for the code, as its card said.
                            Text(code.note).kit(.small).foregroundStyle(Kit.muted)
                                .multilineTextAlignment(.center)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, Kit.s24)
                    .padding(.horizontal, Kit.s16)
                    .background(Kit.sunken, in: Kit.continuous(Kit.radiusPanel))
                    .overlay(Kit.continuous(Kit.radiusPanel).strokeBorder(Kit.border, lineWidth: Kit.border1))
                    ButtonRow {
                        Button {
                            UIPasteboard.general.string = code.copy
                            Haptic.selection()
                            withAnimation(Motion.animation(.state)) { copied = true }
                            DispatchQueue.main.asyncAfter(deadline: .now() + Motion.copiedMs / 1000) {
                                withAnimation(Motion.animation(.state)) { copied = false }
                            }
                        } label: {
                            Label(copied ? "Copied" : code.copyLabel, systemImage: copied ? "checkmark" : "doc.on.doc")
                        }
                        .kitButton(.secondary, fill: true)
                    }
                }
                .kitSheetPage()
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 }
            }
            .scrollBounceBehavior(.basedOnSize)
            .background(Kit.background.ignoresSafeArea())
            .kitSheetBar()
            .navigationTitle(code.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
                .kitFlat()
            }
        }
        .fittedDetent(height)
        .presentationDragIndicator(.visible)
        .privacyCover(code.secret)
    }
}

/// The system's share sheet over whatever is in front, for words to keep
/// or send (a recovery code to a password manager, Notes, Files or Print).
@MainActor
func presentShareSheet(_ text: String) {
    let scene = UIApplication.shared.connectedScenes
        .compactMap { $0 as? UIWindowScene }
        .first { $0.activationState == .foregroundActive }
    guard var top = scene?.keyWindow?.rootViewController else { return }
    while let shown = top.presentedViewController { top = shown }
    let sheet = UIActivityViewController(activityItems: [text], applicationActivities: nil)
    // An iPad shows it as a popover: from the middle of what is in front.
    if let popover = sheet.popoverPresentationController {
        popover.sourceView = top.view
        popover.sourceRect = CGRect(x: top.view.bounds.midX, y: top.view.bounds.midY, width: 0, height: 0)
        popover.permittedArrowDirections = []
    }
    top.present(sheet, animated: true)
}

extension View {
    /// A sheet as tall as what it holds (its bar and grabber added), up to
    /// the large detent; before it is measured, the medium one.
    func fittedDetent(_ contentHeight: CGFloat) -> some View {
        modifier(FittedDetent(contentHeight: contentHeight))
    }

    /// While the app is in the app switcher or behind a system sheet, what
    /// is on screen is covered, so a secret is not in its snapshot.
    func privacyCover(_ on: Bool = true) -> some View {
        modifier(PrivacyCover(on: on))
    }

    /// What scrolls under the status bar passes under the page's ground
    /// there, as under a navigation bar's: nothing shows through the clock.
    func statusBarScrim() -> some View {
        overlay(alignment: .top) {
            GeometryReader { proxy in
                VStack(spacing: 0) {
                    Kit.background.frame(height: proxy.safeAreaInsets.top)
                    LinearGradient(
                        colors: [Kit.background, Kit.background.opacity(0)], startPoint: .top, endPoint: .bottom
                    )
                    .frame(height: Kit.s12)
                }
                .ignoresSafeArea(edges: .top)
            }
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        }
    }
}

private struct FittedDetent: ViewModifier {
    let contentHeight: CGFloat

    func body(content: Content) -> some View {
        // The inline bar (56) and the grabber's space above it (10).
        let fitted = PresentationDetent.height(contentHeight + 66)
        if contentHeight > 0 {
            content.presentationDetents([fitted])
        } else {
            content.presentationDetents([.medium])
        }
    }
}

private struct PrivacyCover: ViewModifier {
    let on: Bool
    @Environment(\.scenePhase) private var phase

    func body(content: Content) -> some View {
        content.overlay {
            if on && phase != .active {
                ZStack {
                    Kit.background
                    Logo(height: 28)
                }
                .ignoresSafeArea()
                .accessibilityHidden(true)
            }
        }
    }
}

// MARK: Meter

/// The connection's quality, by the desktop viewer's measure
/// (`Recent::level` in crates/pace-viewer/src/window/status.rs).
enum Quality {
    case excellent, good, fair, poor

    /// The core's grade (`quality_level`): the path, then the delay the
    /// bar shows beside the word, the same in every app.
    init(stats: SessionStats, troubled: Bool) {
        let level = Int(qualityLevel(stats: stats, troubled: troubled))
        self = [.excellent, .good, .fair, .poor][min(level, 3)]
    }

    var bars: Int {
        switch self {
        case .excellent: return 4
        case .good: return 3
        case .fair: return 2
        case .poor: return 1
        }
    }

    var word: String {
        switch self {
        case .excellent: return "Excellent"
        case .good: return "Good"
        case .fair: return "Fair"
        case .poor: return "Poor"
        }
    }

    /// The lit bars' color, as on the desktop: the text color while the
    /// connection is good (the lamp beside the Meter is the one green),
    /// the warning and danger colors as it worsens.
    var color: Color {
        switch self {
        case .excellent, .good: return Kit.text
        case .fair: return Kit.warning
        case .poor: return Kit.danger
        }
    }
}

/// Four bars rising left to right, 4 to 16 tall, 2 wide, 2 apart.
struct Meter: View {
    let quality: Quality

    var body: some View {
        HStack(alignment: .bottom, spacing: Kit.s2) {
            ForEach(0..<4) { i in
                Rectangle()
                    .fill(i < quality.bars ? quality.color : Kit.borderStrong)
                    .frame(width: 2, height: CGFloat(4 * (i + 1)))
            }
        }
        .frame(height: 16, alignment: .bottom)
        .animation(Motion.animation(.state), value: quality.bars)
        .accessibilityLabel("Connection \(quality.word)")
    }
}

// MARK: QR Panel

/// The code, ink on a white panel in the screen shape, with a quiet zone of
/// four squares, in both themes; each square a whole number of pixels.
struct QRPanel: View {
    let text: String
    /// About how wide the panel may be, in points.
    var width: CGFloat = 220
    @Environment(\.displayScale) private var scale

    var body: some View {
        if let (image, modules) = qrModules(text) {
            let total = CGFloat(modules + 8)
            let perModule = max(1, floor(width * scale / total))
            let side = perModule * total / scale
            Image(uiImage: image)
                .interpolation(.none)
                .resizable()
                .frame(width: perModule * CGFloat(modules) / scale, height: perModule * CGFloat(modules) / scale)
                .frame(width: side, height: side)
                .background(Kit.qrPanel, in: Kit.continuous(Kit.radiusPanel))
                .overlay(Kit.continuous(Kit.radiusPanel).strokeBorder(Kit.borderStrong, lineWidth: Kit.border1))
        }
    }
}

// MARK: Notice and Banner

/// Something finished: at the top on a phone, a lamp or the quiet check,
/// one line, at most one more. How long it stays is the core's
/// (`noticeMs`); `NoticeStack` holds and puts it away. Its shape is every
/// app's (brand/README.md, "Notice and Banner"; tokens.json "notice"):
/// `NoticeLayout` places it.
struct Notice: View {
    var lamp: LampKind?
    var icon: String?
    /// Still going ("Waking studio…"): the spinner in the mark's place.
    var working = false
    let text: String
    var detail: String?
    /// The one optional action: its name and what it does.
    var action: (String, () -> Void)?
    /// Puts it away: drawn as its close mark, at the end of its first line.
    var dismiss: (() -> Void)?
    /// Over a session's picture: it hugs its words, at most
    /// `Tokens.Notice.width` wide, in less padding, to cover as little of
    /// the picture as it can.
    var overPicture = false

    private var marked: Bool { working || lamp != nil || icon != nil }

    var body: some View {
        NoticeLayout(
            overPicture: overPicture, marked: marked, closable: dismiss != nil,
            hasAction: action != nil, firstLine: TypeStyle.label.lineBox
        ) {
            words
            if let dismiss {
                Button(action: dismiss) {
                    Image(systemName: "xmark")
                        .font(.system(size: Tokens.Notice.closeIcon * 0.75, weight: .semibold))
                        .foregroundStyle(Kit.muted)
                        .frame(width: Tokens.Notice.close, height: Tokens.Notice.close)
                        // A finger's target around the mark.
                        .padding(Kit.s8)
                        .contentShape(Rectangle())
                        .padding(-Kit.s8)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Dismiss")
            }
            if let (name, perform) = action {
                Button(name, action: perform).kitButton(.secondary)
            }
        }
        .background(Kit.popover, in: Kit.continuous(Kit.radiusPanel))
        .overlay(Kit.continuous(Kit.radiusPanel).strokeBorder(Kit.floatBorder, lineWidth: Kit.border1))
        .floatingShadow()
        .accessibilityElement(children: .contain)
    }

    /// The mark and the words. Each line's box is the kit's line height
    /// with the glyphs in its middle, as every platform sets a line, so
    /// the caps sit where the layout puts the line's middle.
    private var words: some View {
        HStack(alignment: .top, spacing: Tokens.Notice.markGap) {
            // Each mark in a slot the icon's width, on the first line's
            // middle, so every notice's words start in one column.
            if marked {
                Group {
                    if working {
                        KitSpinner(size: 12, color: Kit.muted)
                    } else if let lamp {
                        Lamp(kind: lamp)
                    } else if let icon {
                        Image(systemName: icon).font(.system(size: 15)).foregroundStyle(Kit.muted)
                    }
                }
                .frame(width: Kit.icon, height: TypeStyle.label.lineBox)
            }
            VStack(alignment: .leading, spacing: Tokens.Notice.lineGap) {
                sentence(text).kit(.label).foregroundStyle(Kit.text)
                    .padding(.vertical, TypeStyle.label.extraLeading / 2)
                if let detail {
                    sentence(detail).kit(.small).foregroundStyle(Kit.muted)
                        .padding(.vertical, TypeStyle.small.extraLeading / 2)
                }
            }
            .fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
    }
}

/// Places a notice's parts as every app does (`notice_frame` in
/// pace-client's kit, tokens.json "notice"): its words (with their mark)
/// after the padding; the close mark's box centered on the first line, its
/// icon `padding.x` from the edge as the words are on the other side; one
/// line alone centered in the notice, several centered as a block; the
/// action `action-gap` under the words, in their column. Over a page it
/// takes the width offered, at most `notice.width`; over a picture it hugs
/// its words. Subviews: the words, then the close mark if `closable`, then
/// the action if `hasAction`.
struct NoticeLayout: Layout {
    let overPicture: Bool
    let marked: Bool
    let closable: Bool
    let hasAction: Bool
    /// The first line's box: the close mark is centered on it.
    let firstLine: CGFloat

    private typealias T = Tokens.Notice

    private var pad: (x: CGFloat, y: CGFloat) {
        overPicture ? (T.PicturePadding.x, T.PicturePadding.y) : (T.Padding.x, T.Padding.y)
    }
    private var closeInset: CGFloat { pad.x - (T.close - T.closeIcon) / 2 }
    private var afterWords: CGFloat { closable ? T.closeGap + T.close + closeInset : pad.x }
    private var markSlot: CGFloat { marked ? Kit.icon + T.markGap : 0 }

    private struct Placed {
        var width: CGFloat, height: CGFloat
        var words: CGSize, wordsTop: CGFloat
        var action: CGSize, actionY: CGFloat
    }

    private func place(_ proposal: ProposedViewSize, _ subviews: Subviews) -> Placed {
        let room = min(proposal.width ?? T.width, T.width)
        let wordsRoom = max(room - pad.x - afterWords, 40)
        let words = subviews[0].sizeThatFits(ProposedViewSize(width: wordsRoom, height: nil))
        let action = hasAction ? subviews[subviews.count - 1].sizeThatFits(.unspecified) : .zero
        let wordsWidth = overPicture ? min(max(words.width, markSlot + action.width), wordsRoom) : wordsRoom
        let row = closable ? max(words.height, T.close) : words.height
        let actionY = pad.y + row + T.actionGap
        let height = hasAction ? actionY + action.height + pad.y : pad.y + row + pad.y
        return Placed(
            width: pad.x + wordsWidth + afterWords, height: height,
            words: CGSize(width: wordsWidth, height: words.height),
            wordsTop: pad.y + (row - words.height) / 2,
            action: action, actionY: actionY)
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let p = place(proposal, subviews)
        return CGSize(width: p.width, height: p.height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let p = place(ProposedViewSize(width: bounds.width, height: nil), subviews)
        let origin = bounds.origin
        subviews[0].place(
            at: CGPoint(x: origin.x + pad.x, y: origin.y + p.wordsTop),
            proposal: ProposedViewSize(p.words))
        if closable {
            subviews[1].place(
                at: CGPoint(
                    x: origin.x + p.width - closeInset - T.close,
                    y: origin.y + p.wordsTop + firstLine / 2 - T.close / 2),
                proposal: ProposedViewSize(width: T.close, height: T.close))
        }
        if hasAction {
            subviews[subviews.count - 1].place(
                at: CGPoint(x: origin.x + pad.x + markSlot, y: origin.y + p.actionY),
                proposal: ProposedViewSize(p.action))
        }
    }
}

enum BannerKind {
    case warning, danger

    var soft: Color { self == .warning ? Kit.warningSoft : Kit.dangerSoft }
    var lamp: LampKind { self == .warning ? .warning : .failed }
}

/// Stays until its cause is gone: on the surface, its tone in the mark,
/// what is wrong, and one button that fixes it.
struct Banner: View {
    let kind: BannerKind
    let text: String
    var action: String?
    var perform: (() -> Void)?

    var body: some View {
        KitBanner(lamp: kind.lamp) {
            sentence(text).kit(.small).foregroundStyle(Kit.text)
                .textSelection(.enabled)
        } button: {
            if let action, let perform {
                Button(action, action: perform).kitButton(.secondary)
            }
        }
    }
}

/// A banner's mark (brand/README.md, "Notice and Banner"): its lamp, or
/// the spinner while something runs (`nil`), in a small well of its tone's
/// soft color. The tone shows here, so the banner stays on the surface.
struct ToneMark: View {
    let lamp: LampKind?

    private var well: Color {
        switch lamp {
        case .failed: return Kit.dangerSoft
        case .warning, nil: return Kit.warningSoft
        case .live: return Kit.liveSoft
        default: return Kit.sunken
        }
    }

    var body: some View {
        ZStack {
            Kit.continuous(Kit.radiusControl).fill(well)
            if let lamp { Lamp(kind: lamp) } else { KitSpinner(size: 12, color: Kit.text) }
        }
        .frame(width: 28, height: 28)
        .accessibilityHidden(true)
    }
}

/// A banner (brand/README.md, "Notice and Banner"): on the surface with
/// its border, the tone's mark, the words (a title in Label type and what
/// is wrong under it in Small), and one button: at the right when wide,
/// under the words on a phone. `floating`:
/// over a terminal, a list or a picture, with the strong border and the
/// float's shadow.
struct KitBanner<Words: View, Press: View>: View {
    let lamp: LampKind?
    /// Its title, when given apart from the words: drawn on the mark's
    /// line, so on a phone the words and the button take the banner's
    /// whole width (brand/README.md, "Notice and Banner").
    var title: String? = nil
    var floating = false
    /// Puts it away: the close mark at its top right, named Dismiss.
    var dismiss: (() -> Void)? = nil
    @ViewBuilder let words: Words
    @ViewBuilder let button: Press
    @Environment(\.horizontalSizeClass) private var size
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        // Wide, the button stands at the right, centered on the words; on
        // a phone it goes under them, so the words keep the width and
        // every line starts at one edge. The mark sits on the title's line.
        let wide = size == .regular
        if !wide && (title != nil || typeSize.isAccessibilitySize) {
            stacked
        } else {
            beside(wide: wide)
        }
    }

    /// On a phone: the mark, the title and Dismiss on one line, then the
    /// words and the button at the banner's whole width, so neither the
    /// mark's column nor the close mark's narrows them to a few words a
    /// line.
    private var stacked: some View {
        VStack(alignment: .leading, spacing: Kit.s12) {
            HStack(spacing: Kit.s12) {
                ToneMark(lamp: lamp)
                if let title {
                    Text(title).kit(.label).foregroundStyle(Kit.text)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: Kit.s8)
                if let dismiss {
                    Button(action: dismiss) {
                        Image(systemName: "xmark").font(.system(size: Kit.icon, weight: .regular))
                    }
                    .buttonStyle(IconButtonStyle())
                    .accessibilityLabel("Dismiss")
                }
            }
            VStack(alignment: .leading, spacing: Kit.s2) { words }
                .fixedSize(horizontal: false, vertical: true)
            button.environment(\.stackedButtons, true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(Kit.s12)
        .background(Kit.surface, in: Kit.continuous(Kit.radiusPanel))
        .overlay(
            Kit.continuous(Kit.radiusPanel)
                .strokeBorder(floating ? Kit.borderStrong : Kit.border, lineWidth: Kit.border1)
        )
        .modifier(FloatsIf(on: floating))
        .accessibilityElement(children: .contain)
    }

    private func beside(wide: Bool) -> some View {
        HStack(alignment: wide ? .center : .top, spacing: Kit.s12) {
            ToneMark(lamp: lamp)
            VStack(alignment: .leading, spacing: Kit.s12) {
                VStack(alignment: .leading, spacing: Kit.s2) {
                    if let title { Text(title).kit(.label).foregroundStyle(Kit.text) }
                    words
                }
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, wide ? 0 : 3)
                // Under the words, its buttons fill the width, two side
                // by side at one width.
                if !wide { button.environment(\.stackedButtons, true) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if wide { button }
            if let dismiss {
                Button(action: dismiss) {
                    Image(systemName: "xmark").font(.system(size: Kit.icon, weight: .regular))
                }
                .buttonStyle(IconButtonStyle())
                .padding(-Kit.s8)
                .accessibilityLabel("Dismiss")
            }
        }
        .padding(Kit.s12)
        .background(Kit.surface, in: Kit.continuous(Kit.radiusPanel))
        .overlay(
            Kit.continuous(Kit.radiusPanel)
                .strokeBorder(floating ? Kit.borderStrong : Kit.border, lineWidth: Kit.border1)
        )
        .modifier(FloatsIf(on: floating))
        .accessibilityElement(children: .contain)
    }
}

/// The float's shadow, only on a banner that floats.
private struct FloatsIf: ViewModifier {
    let on: Bool
    func body(content: Content) -> some View {
        if on { content.floatingShadow() } else { content }
    }
}

/// Its one view at its own width, or at `width` where it would be wider.
struct AtMost: Layout {
    let width: CGFloat

    private func room(_ proposal: ProposedViewSize) -> ProposedViewSize {
        ProposedViewSize(width: min(proposal.width ?? width, width), height: proposal.height)
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        subviews.first?.sizeThatFits(room(proposal)) ?? .zero
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews.first?.place(at: bounds.origin, proposal: ProposedViewSize(bounds.size))
    }
}

/// A list that goes on past its top or foot fades into it there, as the strip
/// does, so what is cut never looks broken.
struct FadesWhereCut: ViewModifier {
    @State private var cut = ScrollCut(top: false, bottom: false)

    func body(content: Content) -> some View {
        content
            .modifier(TrackScrollCut(cut: $cut))
            // A mask is its opacity alone.
            .mask {
                VStack(spacing: 0) {
                    edge(cut.top, .top)
                    Kit.text
                    edge(cut.bottom, .bottom)
                }
            }
    }

    private func edge(_ on: Bool, _ at: UnitPoint) -> some View {
        LinearGradient(
            colors: [Kit.text.opacity(on ? 0 : 1), Kit.text], startPoint: at, endPoint: at == .top ? .bottom : .top)
            .frame(height: Kit.s24)
    }
}

// MARK: Page Header & Section Heading

/// Editorial top-level page header on the page canvas (brand/README.md,
/// "Page Head"): Display title on the left, optional trailing actions on
/// the title's line, and an optional muted subtitle beneath.
struct PageHeader<Trailing: View>: View {
    let title: String
    var subtitle: String?
    @ViewBuilder let trailing: Trailing

    init(_ title: String, subtitle: String? = nil, @ViewBuilder trailing: () -> Trailing) {
        self.title = title
        self.subtitle = subtitle
        self.trailing = trailing()
    }

    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.horizontalSizeClass) private var width

    var body: some View {
        VStack(alignment: .leading, spacing: Kit.s4) {
            if typeSize.isAccessibilitySize {
                // At the largest text sizes the title has its line to itself
                // and the actions take the next, so neither runs off the page.
                titleText
                HStack(spacing: Kit.s12) { trailing }
            } else {
                HStack(alignment: .center, spacing: Kit.s12) {
                    // Beside buttons a page's name is whole, and they have
                    // the rest of the line.
                    if Trailing.self == EmptyView.self {
                        titleText
                    } else {
                        titleText.lineLimit(1).fixedSize()
                    }
                    Spacer(minLength: Kit.s8)
                    trailing.layoutPriority(1)
                }
            }
            if let subtitle, !subtitle.isEmpty {
                sentence(subtitle)
                    .kit(.body)
                    .foregroundStyle(Kit.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        // Over the cards' pictures and not their corners.
        .padding(.horizontal, width == .regular ? 0 : Tokens.Layout.PagePhone.headInset)
    }

    private var titleText: some View {
        Text(title)
            .kit(.display)
            .foregroundStyle(Kit.text)
            .lineLimit(2)
            .accessibilityAddTraits(.isHeader)
    }
}

extension PageHeader where Trailing == EmptyView {
    init(_ title: String, subtitle: String? = nil) {
        self.init(title, subtitle: subtitle) { EmptyView() }
    }
}

/// Section heading above a group of cards, with an optional quiet count
/// beside it (matching the desktop app's section headers).
struct SectionHeading: View {
    let title: String
    var count: Int?

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: Kit.s8) {
            Text(title)
                .kit(.heading)
                .foregroundStyle(Kit.text)
                .accessibilityAddTraits(.isHeader)
            if let count {
                Text("\(count)")
                    .kit(.status)
                    .foregroundStyle(Kit.muted)
                    .monospacedDigit()
            }
        }
    }
}

// MARK: Empty State

/// What will be here, one sentence, and the one button that puts
/// something here, composed in a card on the content's left edge
/// (brand/README.md, "States"). With a lamp, it is the Error state.
struct EmptyState<Actions: View>: View {
    let title: String
    let text: String
    var lamp: LampKind?
    var glyph: KitIcon.Name?
    @ViewBuilder let actions: Actions

    var body: some View {
        Card {
            VStack(alignment: .leading, spacing: Kit.s12) {
                if let glyph {
                    DeviceGlyph(kind: glyph)
                }
                VStack(alignment: .leading, spacing: Kit.s8) {
                    HStack(spacing: Kit.s12) {
                        if let lamp { Lamp(kind: lamp) }
                        Text(title).kit(.heading).foregroundStyle(Kit.text)
                    }
                    sentence(text).kit(.small).foregroundStyle(Kit.muted)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if Actions.self != EmptyView.self {
                    // Its buttons share one width: the card's.
                    VStack(alignment: .leading, spacing: Kit.s8) { actions }
                        .environment(\.stackedButtons, true)
                        .padding(.top, Kit.s4)
                }
            }
            .padding(.vertical, Kit.s4)
        }
    }
}

/// The Loading state (brand/README.md, "States"): nothing for the first
/// second, then the 12 spinner and what is being done, where the first row
/// would be.
struct LoadingLine: View {
    let text: String
    @State private var shown = false

    var body: some View {
        HStack(spacing: Kit.s8) {
            KitSpinner(size: 12)
            Text(text).kit(.small).foregroundStyle(Kit.muted)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .opacity(shown ? 1 : 0)
        .task {
            try? await Task.sleep(for: .seconds(1))
            withAnimation(Motion.animation(.state)) { shown = true }
        }
    }
}

// MARK: Steps

// A step's state is the core's (`pace_client::flow::StepState`: done,
// current, later).

/// One numbered step: open while current, folded to a line with a lamp
/// once done, muted until its turn.
/// A numbered step (brand/README.md, "Steps"), the same anatomy on every
/// platform: a 24 mark (the current step's number on the surface with the
/// strong border, a later one's faint inside the border, a finished one's
/// green lamp), its title in Heading type centered on the mark's line with
/// what `beside` draws at that line's right (Edit Name, Change), and the
/// current step's content in the title's column under it.
struct Step<Beside: View, Content: View>: View {
    let number: Int
    let title: String
    let state: StepState
    /// What rides on the title's line once the step is reached: a done
    /// step's way back (Edit Name, Change).
    @ViewBuilder var beside: Beside
    @ViewBuilder let content: Content

    private let mark: CGFloat = 24

    var body: some View {
        HStack(alignment: .top, spacing: Kit.s12) {
            ZStack {
                if state == .done {
                    Lamp(kind: .live)
                } else {
                    Circle()
                        .fill(state == .current ? Kit.surface : .clear)
                        .overlay(Circle().strokeBorder(state == .current ? Kit.borderStrong : Kit.border, lineWidth: Kit.border1))
                    Text("\(number)").kit(.codeMedium)
                        .foregroundStyle(state == .current ? Kit.text : Kit.faint)
                }
            }
            .frame(width: mark, height: mark)
            VStack(alignment: .leading, spacing: Kit.s12) {
                // The title's line is the mark's height, the title
                // centered on it; the way back reaches past it as a Quiet
                // button's fill does.
                HStack(alignment: .center, spacing: Kit.s8) {
                    Text(unbroken(title)).kit(.heading)
                        .foregroundStyle(state == .later ? Kit.faint : (state == .done ? Kit.muted : Kit.text))
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if state != .later { beside.padding(.vertical, -(Kit.control - mark) / 2) }
                }
                .frame(minHeight: mark)
                if state == .current { content }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .accessibilityElement(children: .contain)
    }
}

// MARK: Pages and Sheets

extension View {
    /// The shadow of something floating, only in the light theme.
    func floatingShadow() -> some View {
        modifier(FloatingShadow())
    }

    /// A page: the background color behind a column that stops at the
    /// page's width, with a phone's or a tablet's margins.
    func kitPage(max: CGFloat = Kit.pageMax) -> some View {
        modifier(KitPage(sheet: false, most: max))
    }

    /// The content of a sheet: a phone sheet's margins, or a dialog's on a
    /// tablet.
    func kitSheetPage() -> some View {
        modifier(KitPage(sheet: true))
    }

    /// A sheet from the bottom: an opaque surface with a border and the
    /// sheet's corner, with the appearance carried in.
    func kitSheet() -> some View {
        modifier(KitSheet())
    }

    /// A sheet's navigation bar: the sheet's own ground, opaque, with the
    /// border under it, so the sheet reads as one piece rather than a
    /// white bar over a paper page. Put inside the sheet's
    /// NavigationStack.
    func kitSheetBar() -> some View {
        toolbarBackground(Kit.background, for: .navigationBar)
            .toolbarBackground(.visible, for: .navigationBar)
    }
}

private struct KitPage: ViewModifier {
    let sheet: Bool
    var most = Kit.pageMax
    @Environment(\.horizontalSizeClass) private var width

    func body(content: Content) -> some View {
        let wide = width == .regular
        content
            .frame(maxWidth: most, alignment: .leading)
            .padding(sheet ? (wide ? Kit.sheetTablet : Kit.sheetPhone) : (wide ? Kit.pageTablet : Kit.pagePhone))
            .frame(maxWidth: .infinity)
            .background(Kit.background.ignoresSafeArea())
    }
}

extension ToolbarContent {
    /// A bar's item on the bar itself, with none of the system's glass
    /// behind it (`Kit.opaqueBars`).
    @ToolbarContentBuilder func kitFlat() -> some ToolbarContent {
        if #available(iOS 26.0, *) {
            sharedBackgroundVisibility(Kit.opaqueBars ? .hidden : .automatic)
        } else {
            self
        }
    }
}

private struct FloatingShadow: ViewModifier {
    @Environment(\.colorScheme) private var scheme

    func body(content: Content) -> some View {
        // tokens.json "elevation.popover" and "theme.light.shadow": a CSS
        // blur is twice SwiftUI's radius.
        let shadow = Tokens.Elevation.Popover.Light.shadow
        content.shadow(
            color: scheme == .dark ? .clear : Color(uiColor: KitUI.shadow), radius: shadow[2] / 2, y: shadow[1])
    }
}

/// Monochrome brand-kit toggle switch matching desktop (`widgets/field.rs`)
/// and Android (`KitSwitch`): uses the `accent` track with an `onAccent` thumb
/// when ON so dark mode never renders a white thumb on a near-white track.
struct KitToggleStyle: ToggleStyle {
    var hideLabel = false
    /// Its change is being made: the spinner in the thumb, undimmed, and
    /// it takes no press (brand/README.md, "Switch").
    var pending = false
    @Environment(\.accent) private var accent
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        let on = configuration.isOn
        let pill = Button {
            Haptic.selection()
            withAnimation(Motion.animation(.move)) {
                configuration.isOn.toggle()
            }
        } label: {
            ZStack(alignment: on ? .trailing : .leading) {
                Capsule(style: .continuous)
                    .fill(on ? accent.accent : Kit.borderStrong)
                    .frame(width: 46, height: 26)
                Circle()
                    .fill(on ? accent.onAccent : Kit.switchThumb)
                    // While off, its edge: a faded (disabled) switch in the
                    // light theme keeps its thumb seen.
                    .overlay { if !on { Circle().strokeBorder(Kit.borderStrong, lineWidth: Kit.border1) } }
                    .frame(width: 22, height: 22)
                    .overlay { if pending { KitSpinner(size: 12, color: on ? accent.accent : Kit.muted) } }
                    .padding(2)
            }
            .frame(minWidth: 46, minHeight: Kit.control, alignment: .trailing)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .allowsHitTesting(!pending)
        .opacity(enabled ? 1 : Kit.disabledOpacity)
        .accessibilityAddTraits(.isButton)
        .accessibilityValue(on ? "On" : "Off")

        if hideLabel {
            pill
                .accessibilityRepresentation {
                    Toggle(isOn: configuration.$isOn) { configuration.label }
                }
        } else {
            HStack(spacing: Kit.s12) {
                configuration.label
                Spacer(minLength: 0)
                pill
            }
        }
    }
}

private struct KitSheet: ViewModifier {
    @ObservedObject private var appearance = Appearance.shared

    func body(content: Content) -> some View {
        content
            .modifier(AppearanceRoot(appearance: appearance))
            .presentationCornerRadius(Kit.radiusSheet)
            .presentationBackground {
                UnevenRoundedRectangle(topLeadingRadius: Kit.radiusSheet, topTrailingRadius: Kit.radiusSheet, style: .continuous)
                    .fill(Kit.background)
                    .overlay(
                        UnevenRoundedRectangle(topLeadingRadius: Kit.radiusSheet, topTrailingRadius: Kit.radiusSheet, style: .continuous)
                            .strokeBorder(Kit.borderStrong, lineWidth: Kit.border1)
                    )
                    .ignoresSafeArea()
            }
    }
}

/// A QR code of `text` at one pixel a square, in the kit's QR ink on its
/// panel, and its width in squares.
@MainActor func qrModules(_ text: String) -> (UIImage, Int)? {
    let filter = CIFilter(name: "CIQRCodeGenerator")
    filter?.setValue(Data(text.utf8), forKey: "inputMessage")
    filter?.setValue("M", forKey: "inputCorrectionLevel")
    let tint = CIFilter(name: "CIFalseColor")
    tint?.setValue(filter?.outputImage, forKey: kCIInputImageKey)
    tint?.setValue(CIColor(color: KitUI.qrInk), forKey: "inputColor0")
    tint?.setValue(CIColor(color: KitUI.qrPanel), forKey: "inputColor1")
    guard let output = tint?.outputImage,
        let image = CIContext().createCGImage(output, from: output.extent)
    else { return nil }
    return (UIImage(cgImage: image), Int(output.extent.width))
}

/// The logo (brand/logo/lockup.svg): drawn from its file, never typed in a
/// font, at a height the caller picks.
struct Logo: View {
    var height: CGFloat = 28

    var body: some View {
        Image("Logo")
            .resizable()
            .scaledToFit()
            .frame(height: height)
            .accessibilityLabel("Pace Remote")
    }
}

/// The wordmark (brand/logo/wordmark.svg), for About: the app's icon is
/// already the tile.
struct Wordmark: View {
    var height: CGFloat = 20

    var body: some View {
        Image("Wordmark")
            .resizable()
            .scaledToFit()
            .frame(height: height)
            .accessibilityLabel("Pace Remote")
    }
}

/// The mark alone (brand/logo/mark.svg): at the rail's top.
struct Mark: View {
    var height: CGFloat = 20

    var body: some View {
        Image("Mark")
            .resizable()
            .scaledToFit()
            .frame(height: height)
            .accessibilityLabel("Pace Remote")
    }
}

/// A sentence with what is between backticks (a command, a code) set in
/// Mono, as the kit asks of anything typed or copied (brand/README.md,
/// "Code Block"); the rest takes the font around it (`.kit(...)`). A
/// flag (`--hosts`, `-p`) or a path (`~/Projects`, `/etc/hosts`) the
/// sentence holds without backticks is set in Mono too: Host Grotesk's
/// hyphen runs nearly to its edges, so two of them read as one long dash.
func sentence(_ text: String) -> Text {
    let parts = text.split(separator: "`", omittingEmptySubsequences: false)
    var out = Text(verbatim: "")
    for (i, part) in parts.enumerated() where !part.isEmpty {
        if i % 2 == 1 {
            out = out + code(String(part))
        } else {
            out = out + prose(String(part))
        }
    }
    return out
}

/// Something a computer said (a host's reason, a refusal), set whole in
/// Mono so it reads exactly as it was written; its backticks add nothing
/// there.
func machine(_ text: String) -> Text {
    code(text.replacingOccurrences(of: "`", with: ""))
}

/// Mono, and a command never breaks at its hyphens: word joiners hold
/// `pace-host` together.
private func code(_ text: String) -> Text {
    Text(verbatim: text.replacingOccurrences(of: "-", with: "\u{2060}-\u{2060}")).font(TypeStyle.code.font)
}

/// A label, a name or a short code that never breaks at its hyphens
/// ("Built-In", "Wi-Fi", "sams-iphone", "Single-use"): a word joiner after
/// each one, so the line breaks at a space instead.
func unbroken(_ text: String) -> String {
    text.replacingOccurrences(of: "-", with: "-\u{2060}")
}

/// The text face, with each flag or path in it in Mono, and no line
/// breaking inside a hyphened word.
private func prose(_ text: String) -> Text {
    var out = Text(verbatim: "")
    var plain = ""
    for (i, word) in text.split(separator: " ", omittingEmptySubsequences: false).enumerated() {
        if i > 0 { plain += " " }
        let w = String(word)
        // Quotes and brackets before, punctuation after, stay in the text face.
        let lead = w.prefix { "(\"'“‘[".contains($0) }
        let rest = w.dropFirst(lead.count)
        let trail = String(rest.reversed().prefix { ".,:;!?)]\"'”’".contains($0) }.reversed())
        let core = String(rest.dropLast(trail.count))
        if isMachineWord(core) {
            out = out + Text(verbatim: plain + lead) + code(core)
            plain = trail
        } else {
            plain += unbroken(w)
        }
    }
    return out + Text(verbatim: plain)
}

/// A flag (`-p`, `--hosts`, `--no-file-drop`), a path (`~/x`, `/x`), a
/// key's fingerprint (`sha256:…`) or an address (`100.64.0.2:47600`).
private func isMachineWord(_ w: String) -> Bool {
    let chars = Array(w)
    guard chars.count >= 2 else { return false }
    if w.hasPrefix("sha256:") { return true }
    let host = w.split(separator: ":", maxSplits: 1).first.map(String.init) ?? w
    if host.split(separator: ".").count == 4, host.allSatisfy({ $0.isNumber || $0 == "." }) { return true }
    if chars[0] == "-" {
        let after = chars[1] == "-" ? (chars.count > 2 ? chars[2] : " ") : chars[1]
        return after.isLetter
    }
    if w.hasPrefix("~/") { return true }
    return chars[0] == "/" && chars[1].isLetter
}
